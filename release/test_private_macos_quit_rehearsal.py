"""Synthetic scope and exact receipt tests; no Mac native action."""
import json
import subprocess
import unittest

import macos_quit_rehearsal as gate


class MacQuitRehearsalTests(unittest.TestCase):
    def completed(self, value=None, *, code=0, stages=None):
        return subprocess.CompletedProcess([], code,
            json.dumps(gate.EXPECTED if value is None else value).encode() + b"\n",
            b"\n".join(gate.MARKERS if stages is None else stages) + b"\n")

    def test_exact_own_menu_proof_has_no_physical_or_crash_claim(self):
        self.assertEqual(gate.decode_result(self.completed()), gate.EXPECTED)
        for field in ("physicalCmdQVerified", "ordinaryPackagedMenuVerified",
                      "webContentProcessTerminationObserved", "externalModelRequestTested",
                      "publicationAuthorized"):
            with self.assertRaises(ValueError):
                gate.decode_result(self.completed({**gate.EXPECTED, field: True}))
        for value in ({**gate.EXPECTED, "nativeMenuActionVerified": 1},
                      {**gate.EXPECTED, "nativeProfileReopenVerified": False},
                      {**gate.EXPECTED, "other": True}):
            with self.assertRaises(ValueError):
                gate.decode_result(self.completed(value))
        for result in (self.completed(code=1), self.completed(stages=gate.MARKERS[:-1]),
                       self.completed(stages=gate.MARKERS[::-1]),
                       self.completed(stages=gate.MARKERS+[b"extra"])):
            with self.assertRaises(ValueError):
                gate.decode_result(result)

    def test_private_feature_uses_own_menu_and_no_renderer_ipc(self):
        root = gate.ROOT / "apps/desktop/src-tauri"
        config = json.loads((gate.ROOT / gate.OVERLAY).read_text())
        self.assertEqual(config["identifier"], "com.ojbkxc.pixh.macos-quit-rehearsal")
        self.assertIs(config["app"]["withGlobalTauri"], False)
        self.assertEqual(config["app"]["security"]["capabilities"], ["pixh-macos-quit-rehearsal"])
        cap = json.loads((root / "capabilities/pixh-macos-quit-rehearsal.json").read_text())
        self.assertIs(cap["local"], False)
        self.assertEqual(cap["permissions"], [])
        source = (root / "src/bin/macos-quit-rehearsal.rs").read_text()
        self.assertIn("macos_menu::configure", source)
        self.assertIn("performActionForItemAtIndex(7)", source)
        self.assertIn("customAction:", source)
        self.assertIn("keyEquivalentModifierMask()", source)
        self.assertIn("owner.shutdown()", source)
        self.assertNotIn(".invoke_handler(", source)
        self.assertNotIn("CGEventPost", source)
        self.assertNotIn("AXUIElement", source)
        self.assertNotIn(".reload(", source)
        self.assertNotIn("app.exit(0)", source)
        main = (root / "src/main.rs").read_text()
        self.assertIn('feature = "native-macos-quit-rehearsal"', main)
        self.assertIn('"--pixh-native-macos-quit-rehearsal"', main)
        workflow = (gate.ROOT / ".github/workflows/native.yml").read_text()
        part = workflow.split("Verify private Mac own-app Quit menu without publication", 1)[1]
        part = part.split("Compile and test exact native model product", 1)[0]
        self.assertIn(f"runner.os == 'macOS' && github.ref == '{gate.BRANCH}' && github.event_name == 'push'", part)
        self.assertIn("--bin pixh-macos-quit-rehearsal", part)
        self.assertNotIn("upload-artifact", part)

    def test_exact_candidate_scope_and_native_architecture(self):
        env = {"GITHUB_ACTIONS":"true","CI":"true","GITHUB_REPOSITORY":"ojbkxc/Pixh",
               "RUNNER_OS":"macOS","RUNNER_ENVIRONMENT":"github-hosted","GITHUB_REF":gate.BRANCH,
               "GITHUB_EVENT_NAME":"push","RUNNER_ARCH":"ARM64","GITHUB_SHA":"a"*40,
               "GITHUB_RUN_ID":"1","GITHUB_RUN_ATTEMPT":"1"}
        self.assertEqual(gate.scope(env,"Darwin","arm64"),"macos-arm64")
        self.assertEqual(gate.scope({**env,"RUNNER_ARCH":"X64"},"Darwin","x86_64"),"macos-x64")
        for key,value in (("GITHUB_REF","refs/heads/main"),("GITHUB_EVENT_NAME","workflow_dispatch"),
                          ("RUNNER_ARCH","X64"),("GITHUB_SHA","bad"),("RUNNER_ENVIRONMENT","self-hosted")):
            with self.assertRaises(ValueError):
                gate.scope({**env,key:value},"Darwin","arm64")
        with self.assertRaises(ValueError):
            gate.scope(env,"Linux","arm64")


if __name__ == "__main__":
    unittest.main()
