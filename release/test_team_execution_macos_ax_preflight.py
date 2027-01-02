"""Source and fixed receipt parsing only. No Mac process or AX call."""
import json
import tempfile
from unittest.mock import Mock, patch
from pathlib import Path
import subprocess
import unittest

from team_execution_macos_ax_preflight import (READY, launch_interval, parse_probe_result,
                                                validate_final_preflight)
import private_normal_launch as normal
from reset_candidate_policy import canonical, sha
from team_execution_acceptance import MAC_AX_ENTRYPOINT


def observed(code=0, stdout=b"", stderr=b""):
    return subprocess.CompletedProcess([], code, stdout, stderr)


class MacTeamAxPreflightTests(unittest.TestCase):
    def test_exact_readonly_observation_never_full_acceptance(self):
        result = parse_probe_result(observed(stdout=json.dumps(READY).encode()))
        self.assertEqual(result["status"], "read-only-ax-exposure-observed")
        self.assertIs(result["nativeConsentVerified"], False)
        self.assertIs(result["controlledExecutionVerified"], False)
        self.assertIs(result["externalNetworkIsolationVerified"], False)

    def test_actual_permission_refusal_is_explicit_blocker(self):
        result = parse_probe_result(observed(
            20, stderr=b"PIXH_MAC_TEAM_AX_PREFLIGHT_REFUSED_20\n"
        ))
        self.assertEqual(result["status"], "blocked")
        self.assertEqual(result["failureStage"], 20)
        self.assertIs(result["axTrusted"], False)
        self.assertIs(result["nativeConsentVerified"], False)
        result = parse_probe_result(observed(
            24, stderr=b"PIXH_MAC_TEAM_AX_PREFLIGHT_REFUSED_24\n"
        ))
        self.assertIsNone(result["axTrusted"])
        self.assertIs(result["webAreaAndControlsExposed"], False)


    def test_fixed_startup_subconditions_are_blockers_not_trust_or_owner_proof(self):
        # No native execution; observe only exact coded refusals.
        for stage in range(31,44):
            with self.subTest(stage=stage):
                result=parse_probe_result(observed(stage,stderr=(
                    f"PIXH_MAC_TEAM_AX_PREFLIGHT_REFUSED_{stage}\n").encode()))
                self.assertEqual(result["status"],"blocked")
                self.assertEqual(result["failureStage"],stage)
                self.assertIsNone(result["axTrusted"])
                self.assertIs(result["exactOwnerWindow"],False)
                self.assertIs(result["nativeConsentVerified"],False)
                self.assertIs(result["controlledExecutionVerified"],False)
                self.assertIs(result["externalNetworkIsolationVerified"],False)
        for code,marker in ((31,32),(40,41),(30,30),(61,61)):
            with self.assertRaises(ValueError):
                parse_probe_result(observed(code,stderr=(
                    f"PIXH_MAC_TEAM_AX_PREFLIGHT_REFUSED_{marker}\n").encode()))
        source=Path(__file__).with_name("macos_team_ax_preflight.swift").read_text(encoding="utf-8")
        for stage in (31,32,33,34,35,37,38,39,40,41,43):
            self.assertIn(f"return {stage}",source)
        for stage in (41,42):
            self.assertIn(f"return ({stage}, nil)",source)
        self.assertNotIn("return 36", source)
        self.assertIn("require(lastStage == 0, lastStage)",source)

    def test_fixed_owned_tree_subconditions_never_claim_owner_or_execution(self):
        for stage in range(44,61):
            with self.subTest(stage=stage):
                result = parse_probe_result(observed(stage,stderr=(
                    f"PIXH_MAC_TEAM_AX_PREFLIGHT_REFUSED_{stage}\n").encode()))
                self.assertEqual(result["status"],"blocked")
                self.assertEqual(result["failureStage"],stage)
                self.assertIsNone(result["axTrusted"])
                for field in ("exactOwnerWindow","webAreaAndControlsExposed",
                              "nativeConsentVerified","controlledExecutionVerified",
                              "externalNetworkIsolationVerified"):
                    self.assertIs(result[field],False)
        for code,marker in ((44,45),(56,57),(61,61),(48,24)):
            with self.assertRaises(ValueError):
                parse_probe_result(observed(code,stderr=(
                    f"PIXH_MAC_TEAM_AX_PREFLIGHT_REFUSED_{marker}\n").encode()))
        source = Path(__file__).with_name("macos_team_ax_preflight.swift").read_text(encoding="utf-8")
        for check in ("systemUptime < deadline, 44", "depth <= 24, 45",
                      "result.count < 512, 46", "AXUIElementGetPid(node, &actual) == .success, 47",
                      "actual == pid, 48", "refuse(49)", "== .success, 50",
                      "refuse(51)", "if !names.contains(kAXChildrenAttribute) { return [] }",
                      ".cannotComplete { refuse(53)", ".invalidUIElement { refuse(54)",
                      "refuse(55)", "next.count <= 256, 56"):
            self.assertIn(check,source)
        self.assertIn("let deadline = ProcessInfo.processInfo.systemUptime + 10",source)
        self.assertLess(source.index("require(actual == pid, 48)"),
                        source.index("let next = children(node, pid, deadline)"))

    def test_source_positive_zero_count_leaf_requires_success_and_retained_owner(self):
        # A source contract check only; the real Apple API is hosted-only.
        source = Path(__file__).with_name("macos_team_ax_preflight.swift").read_text(encoding="utf-8")
        start = source.index("require(status == .noValue, 57)")
        stop = source.index("return []", start)
        proof = source[start:stop]
        ordered = ("require(status == .noValue, 57)",
                   "require(ProcessInfo.processInfo.systemUptime < deadline, 44)",
                   "require(owned(element, pid), 60)",
                   "var count: CFIndex = -1",
                   "AXUIElementGetAttributeValueCount(element, kAXChildrenAttribute as CFString",
                   "&count) == .success, 58)", "require(count == 0, 59)",
                   "require(owned(element, pid), 60)",
                   "require(ProcessInfo.processInfo.systemUptime < deadline, 44)")
        at = 0
        for condition in ordered:
            at = proof.index(condition, at) + len(condition)
        self.assertEqual(proof.count("require(owned(element, pid), 60)"),2)
        self.assertNotIn("return []",proof)
        self.assertNotIn("count <= 0",source)
        self.assertNotIn("return 52",source)
        self.assertNotIn("refuse(52)",source)

    def test_exact_launch_interval_refuses_old_future_reversed_or_malformed(self):
        now = 1_700_000_000_123_456_789
        self.assertEqual(launch_interval((now-2002,now-1),now),
                         ((now-2002)//1000,(now-1)//1000))
        for bounds in ((now,now-1),(now,now+1),(now-90_000_000_000,now),
                       (False,now), (now/1.0,now), [now,now], (now,), (0,now)):
            with self.subTest(bounds=bounds),self.assertRaises(ValueError):
                launch_interval(bounds,now)

    def test_malformed_receipts_and_conflicting_claims_refused(self):
        for field in ("nativeConsentVerified", "controlledExecutionVerified",
                      "externalNetworkIsolationVerified"):
            value = {**READY, field: True}
            with self.assertRaises(ValueError):
                parse_probe_result(observed(stdout=json.dumps(value).encode()))
        for value in ({**READY, "extra": True}, {**READY, "axTrusted": 1}):
            with self.assertRaises(ValueError):
                parse_probe_result(observed(stdout=json.dumps(value).encode()))
        duplicate = json.dumps(READY).replace(
            '"axTrusted": true', '"axTrusted": false, "axTrusted": true'
        )
        with self.assertRaises(ValueError):
            parse_probe_result(observed(stdout=duplicate.encode()))
        for result in (
            observed(20, stderr=b"PIXH_MAC_TEAM_AX_PREFLIGHT_REFUSED_23\n"),
            observed(20, stderr=b"unknown"),
            observed(20, stdout=b"result", stderr=b"PIXH_MAC_TEAM_AX_PREFLIGHT_REFUSED_20\n"),
            observed(stdout=b"A"*2049),
            observed(stdout=json.dumps(READY).encode(), stderr=b"unexpected"),
        ):
            with self.assertRaises(ValueError):
                parse_probe_result(result)


    def test_synthetic_owned_lifecycle_callback_before_existing_close(self):
        # No Popen or actual native close: exercise only the route/order.
        with tempfile.TemporaryDirectory() as loc:
            work=Path(loc)
            proc=Mock(pid=17)
            proc.poll.side_effect=[None,0]
            proc.wait.return_value=0
            events=[]
            def callback(actual,started):
                self.assertIs(actual,proc)
                self.assertEqual(started,(123_000,124_000))
                events.append("read-only")
                return {"status":"blocked"}
            def close(*args,**kwargs):
                self.assertEqual(events,["read-only"])
                events.append("close")
                return Mock(stdout=b"native-window-close-requested")
            def popen(*args,**kwargs):
                self.assertEqual(clock.call_count,1)
                return proc
            with patch.object(normal.time,"time_ns",side_effect=[123_000,124_000]) as clock, \
                 patch.object(normal.subprocess,"Popen",side_effect=popen), \
                 patch.object(normal.subprocess,"run",side_effect=close):
                result=normal.launch_once(work/"pixh","macos-arm64",work,{},"Pixh",before_close=callback)
            self.assertEqual(result,{"status":"blocked"})
            self.assertEqual(events,["read-only","close"])
            with patch.object(normal.subprocess,"Popen") as popen, self.assertRaises(ValueError):
                normal.launch_once(work/"pixh","linux-x64",work,{},"Pixh",before_close=callback)
            popen.assert_not_called()

    def test_final_bound_receipt_rejects_wrong_context_or_false_claim(self):
        context={"entrypoint":MAC_AX_ENTRYPOINT,"target":"macos-arm64","linuxLoopbackRequested":False,
                 "sourceCommit":"a"*40,"sourceTree":"b"*40,"runId":"1","runAttempt":"1",
                 "overlaySha256":"c"*64}
        build={"nativeSha256":"d"*64}
        asset=(32,"e"*64)
        bound={k:context[k] for k in ("sourceCommit","sourceTree","target","runId","runAttempt","overlaySha256")}
        bound.update(nativeSha256=build["nativeSha256"],assetSha256=asset[1],buildReceiptSha256=sha(canonical(build)),
                     probeSourceSha256="f"*64,probeKernelHeaderSha256="2"*64,probeBinarySha256="1"*64,
                     profileStateUnchanged=True,publicationAuthorized=False)
        for observation in (
            parse_probe_result(observed(stdout=json.dumps(READY).encode())),
            parse_probe_result(observed(20,stderr=b"PIXH_MAC_TEAM_AX_PREFLIGHT_REFUSED_20\n")),
            *(parse_probe_result(observed(stage,stderr=(f"PIXH_MAC_TEAM_AX_PREFLIGHT_REFUSED_{stage}\n").encode()))
              for stage in range(31,61)),
        ):
            receipt={**bound,**observation}
            self.assertEqual(validate_final_preflight(receipt,context,build,asset),receipt)
            for key,bad in (("nativeConsentVerified",True),("controlledExecutionVerified",True),
                            ("externalNetworkIsolationVerified",True),("nativeSha256","0"*64),
                            ("assetSha256","0"*64),("probeKernelHeaderSha256","invalid"),
                            ("profileStateUnchanged",False),("publicationAuthorized",True)):
                with self.subTest(key=key),self.assertRaises(ValueError):
                    validate_final_preflight({**receipt,key:bad},context,build,asset)
            with self.assertRaises(ValueError):
                validate_final_preflight(receipt,{**context,"entrypoint":"manual-main"},build,asset)


    def test_synthetic_preflight_only_first_installed_launch_not_reopen(self):
        # No native launch. The existing owner must still close/reopen/cleanup
        # even when the read-only feasibility receipt says blocked.
        with tempfile.TemporaryDirectory() as loc:
            work=Path(loc); root=work/"owned-profile"; native=work/"pixh"
            native.write_bytes(b"synthetic executable")
            expected=(native.stat().st_size,"a"*64)
            receipt={**parse_probe_result(observed(20,stderr=b"PIXH_MAC_TEAM_AX_PREFLIGHT_REFUSED_20\n")),
                     "publicationAuthorized":False}
            observed_identity=(1,2,3,4,(2,2))
            calls=[]
            def fake_launch(native_path,platform,launch_work,env,title,**kwargs):
                calls.append(kwargs)
                if kwargs:
                    return kwargs["before_close"]("owned-synthetic-process",(123_000,124_000))
                return None
            callback=Mock(return_value=receipt)
            with patch.dict(normal.os.environ,{"GITHUB_REPOSITORY":"ojbkxc/Pixh","CI":"true"},clear=True), \
                 patch.object(normal,"file_digest",return_value=expected), \
                 patch.object(normal.os,"access",return_value=True), \
                 patch.object(normal,"fresh_profile",return_value=root), \
                 patch.object(normal,"launch_once",side_effect=fake_launch), \
                 patch.object(normal,"profile_identity",return_value=observed_identity), \
                 patch.object(normal,"verify_product_startup_disabled"), \
                 patch.object(normal,"cleanup_identity",return_value=(1,2)), \
                 patch.object(normal,"remove_owned_profile") as cleanup:
                result=normal.verify_normal_launch(native,"macos-arm64",work,
                    {"product":"Pixh","appIdentifier":"com.ojbkxc.pixh"},expected,
                    installed=True,product_runtime=True,installed_macos_preflight=callback)
            self.assertEqual(len(calls),2)
            self.assertEqual(set(calls[0]),{"before_close"})
            self.assertEqual(calls[1],{})
            callback.assert_called_once_with("owned-synthetic-process",root,(123_000,124_000))
            cleanup.assert_called_once_with(root,"macos-arm64",(1,2))
            self.assertIs(result["normalExitVerified"],True)
            self.assertIs(result["profileReopenVerified"],True)
            self.assertEqual(result["macTeamAxPreflight"],receipt)
            self.assertIs(result["macTeamAxPreflight"]["nativeConsentVerified"],False)
        for platform,installed,product in (("linux-x64",True,True),
                                           ("macos-arm64",False,True),
                                           ("macos-arm64",True,False)):
            with self.assertRaisesRegex(ValueError,"normal-macos-preflight-scope"):
                normal.verify_normal_launch(Path("/not-read"),platform,Path("/not-read"),{},(0,""),
                    installed=installed,product_runtime=product,installed_macos_preflight=Mock())

    def test_swift_source_has_no_native_mutation_action(self):
        source = Path(__file__).with_name("macos_team_ax_preflight.swift").read_text(encoding="utf-8")
        self.assertIn("AXIsProcessTrusted()", source)
        self.assertIn("AXUIElementGetPid", source)
        self.assertIn("app.executableURL", source)
        self.assertNotIn("app.launchDate", source)
        for required in ("proc_pidinfo", "PROC_PIDTBSDINFO", "pbi_ppid", "pbi_uid",
                         "pbi_start_tvsec", "pbi_start_tvusec", "lower <= birth, birth <= upper",
                         "previous != birth", "owner == getppid()", "app.isActive"):
            self.assertIn(required, source)
        header = Path(__file__).with_name("macos_team_process_identity.h").read_text(encoding="utf-8")
        self.assertIn("#include <libproc.h>", header)
        self.assertIn("#include <sys/proc_info.h>", header)
        self.assertIn("AXUIElementCopyActionNames", source)
        for forbidden in ("AXUIElementPerformAction", "AXUIElementSetAttributeValue",
                          "CGEventPost", "tccutil", "AXMakeProcessTrusted", "NSAppleScript",
                          "terminate()", "activate("):
            self.assertNotIn(forbidden, source)


if __name__ == "__main__":
    unittest.main()
