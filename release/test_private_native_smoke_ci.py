import contextlib
import io
from pathlib import Path
import tempfile
import unittest

from native_smoke_ci import (fixed_diagnostics, MAX_LOG, MODES, team_webview_receipt,
                             team_webview_receipt_failure, team_webview_launch_failure)


class DiagnosticTests(unittest.TestCase):
    def test_reports_only_exact_numeric_markers(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "stdout.log").write_bytes(
                b"PIXH_SMOKE_STAGE_3\nuser secret\nPIXH_SMOKE_STAGE_4 injected\n"
                b"PIXH_SMOKE_FAILURE_101\nPIXH_SMOKE_STAGE_9999\n"
                b"PIXH_RUNTIME_SMOKE_STAGE_107\nPIXH_RUNTIME_SMOKE_FAILURE_45 extra\n"
                b"PIXH_TEAM_CATALOG_SMOKE_STAGE_110\nPIXH_TEAM_CATALOG_SMOKE_FAILURE_99 extra\n")
            (root / "stderr.log").write_bytes(b"PIXH_SMOKE_STAGE_8\n")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                fixed_diagnostics(root)
            self.assertEqual(out.getvalue().splitlines(),
                             ["PIXH_SMOKE_STAGE_3", "PIXH_SMOKE_FAILURE_101",
                              "PIXH_RUNTIME_SMOKE_STAGE_107", "PIXH_TEAM_CATALOG_SMOKE_STAGE_110",
                              "PIXH_SMOKE_STAGE_8"])

    def test_private_runtime_first_response_diagnostic_markers(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            lines = [
                "PIXH_RUNTIME_SMOKE_FAILURE_102",
                *[f"PIXH_RUNTIME_SMOKE_FAILURE_{code}" for code in range(109, 113)],
                *[f"PIXH_RUNTIME_SMOKE_STAGE_{code}" for code in range(120, 161)],
            ]
            (root / "stdout.log").write_bytes(
                ("\n".join(lines) + "\n").encode() +
                b"PIXH_RUNTIME_SMOKE_STAGE_125 raw provider payload\n"
                b"PIXH_RUNTIME_SMOKE_STAGE_1234\n"
                b"unapproved fixture text\n")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                fixed_diagnostics(root)
            self.assertEqual(out.getvalue().splitlines(), lines)

    def test_large_log_is_not_read(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "stdout.log").write_bytes(b"x" * MAX_LOG + b"\nPIXH_SMOKE_STAGE_1\n")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                fixed_diagnostics(root)
            self.assertEqual(out.getvalue(), "")


class TeamWebviewReceiptTests(unittest.TestCase):
    def test_exact_mode_and_required_native_and_observer_stages(self):
        flag, marker = MODES["team-webview"]
        self.assertEqual(flag, "--pixh-native-team-catalog-smoke")
        self.assertEqual(marker, b"PIXH_NATIVE_TEAM_CATALOG_SMOKE_VERIFIED_V1")
        stages = [1, 2, *range(100, 111), 8, 9, 10]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            stderr = root / "stderr.log"
            stdout = root / "stdout.log"
            stdout.write_bytes(marker + b"\n")
            def write(values, extra=b""):
                stderr.write_bytes(b"".join(
                    f"PIXH_TEAM_CATALOG_SMOKE_STAGE_{n}\n".encode() for n in values
                ) + extra)
            write(stages)
            self.assertTrue(team_webview_receipt(root, "Linux"))
            write([*stages, 83, 83])
            self.assertTrue(team_webview_receipt(root, "Windows"))
            self.assertFalse(team_webview_receipt(root, "Linux"))
            for invalid in (stages[:-1], stages + [110],
                            [1, 2, 100, 8, *range(101, 111), 9, 10],
                            [1, 2, 83, *range(100, 111), 8, 9, 10]):
                write(invalid)
                self.assertFalse(team_webview_receipt(root, "Windows"))
            write(stages, b"PIXH_TEAM_CATALOG_SMOKE_FAILURE_105\n")
            self.assertFalse(team_webview_receipt(root, "Windows"))
            write(stages, b"x" * MAX_LOG)
            self.assertFalse(team_webview_receipt(root, "Linux"))
            write(stages)
            stdout.write_bytes(marker + b"\nPIXH_TEAM_CATALOG_SMOKE_FAILURE_1\n")
            self.assertFalse(team_webview_receipt(root, "Linux"))

    def test_fixed_launch_refusals_and_actual_linux_stage_order(self):
        marker = MODES["team-webview"][1]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            stdout, stderr = root / "stdout.log", root / "stderr.log"
            stages = [1, 2, *range(100, 111), 8, 9, 10]
            def encoded(values):
                return b"".join(f"PIXH_TEAM_CATALOG_SMOKE_STAGE_{n}\n".encode()
                                for n in values)
            def normal():
                stdout.write_bytes(marker + b"\n")
                stderr.write_bytes(encoded(stages))
            def reason(timed_out=False, status=0):
                return team_webview_launch_failure(root, "Linux", timed_out, status, marker)
            normal()
            # Exact stages printed by the real Linux job, with synthetic
            # marker/stream reconstruction (not a claim about the raw logs).
            self.assertIsNone(reason())
            # Stage2 may race observer100 after the window is constructed.
            stderr.write_bytes(encoded([1, 100, 2, *range(101, 111), 8, 9, 10]))
            self.assertIsNone(reason())
            normal()
            self.assertEqual(reason(True), 200)
            self.assertEqual(reason(False, 2), 201)
            stdout.unlink()
            self.assertEqual(reason(), 202)
            stdout.write_bytes(b"x" * (MAX_LOG + 1))
            self.assertEqual(reason(), 203)
            stdout.write_bytes(b"prefix " + marker + b"\n")
            self.assertEqual(reason(), 204)
            stdout.write_bytes(marker + b"\n" + marker + b"\n")
            self.assertEqual(reason(), 205)
            normal()
            stderr.unlink()
            self.assertEqual(reason(), 206)
            stderr.write_bytes(b"x" * (MAX_LOG + 1))
            self.assertEqual(reason(), 207)
            normal()
            stderr.write_bytes(encoded(stages) + b"PIXH_TEAM_CATALOG_SMOKE_FAILURE_33\n")
            self.assertEqual(reason(), 208)
            stdout.write_bytes(marker + b"\n" + encoded(stages))
            stderr.write_bytes(b"")
            self.assertIsNone(reason())
            self.assertEqual(team_webview_receipt_failure(root, "Windows"), 209)
            self.assertEqual(team_webview_receipt_failure(root, "macOS"), 209)
            stderr.write_bytes(encoded(stages))
            self.assertEqual(reason(), 209)
            normal()
            stderr.write_bytes(encoded(stages[:-1]))
            self.assertEqual(reason(), 210)
            stderr.write_bytes(encoded([1, 2, *range(100, 110), 8, 9, 10]))
            self.assertEqual(reason(), 211)
            stderr.write_bytes(encoded([1, 2, *range(100, 110), 8, 110, 9, 10]))
            self.assertEqual(reason(), 212)
            stderr.write_bytes(encoded(stages + [83]))
            self.assertEqual(reason(), 213)
            self.assertEqual(team_webview_receipt_failure(root, "Windows"), None)

    def test_linux_single_stdout_stream_exact_markers_no_split_or_cleanup_relaxation(self):
        marker = MODES["team-webview"][1]
        stages = [1, 2, *range(100, 111), 8, 9, 10]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            stdout, stderr = root / "stdout.log", root / "stderr.log"
            def encoded(values):
                return b"".join(f"PIXH_TEAM_CATALOG_SMOKE_STAGE_{n}\n".encode()
                                for n in values)
            def write(out, err, marker_count=1, extra=b""):
                stdout.write_bytes(encoded(out) + (marker + b"\n") * marker_count + extra)
                stderr.write_bytes(encoded(err))
            reason = lambda: team_webview_launch_failure(root, "Linux", False, 0, marker)
            # The same complete ordered stage set may be captured in one
            # stdout stream on Linux; marker count and all other gates persist.
            write(stages, [])
            self.assertIsNone(reason())
            stderr.write_bytes(b"unrelated diagnostic text\n")
            self.assertIsNone(reason())
            stderr.write_bytes(b"PIXH_TEAM_CATALOG_SMOKE_STAGE_110 malformed\n")
            self.assertEqual(reason(), 209)
            write(stages, [], extra=b"PIXH_TEAM_CATALOG_SMOKE_STAGE_110 malformed\n")
            self.assertEqual(reason(), 209)
            write([], stages)
            self.assertIsNone(reason())
            for platform in ("Windows", "macOS"):
                self.assertIsNone(team_webview_launch_failure(root, platform, False, 0, marker))
                write(stages, [])
                self.assertEqual(team_webview_launch_failure(root, platform, False, 0, marker), 209)
                write([], stages)
            # Even if stderr independently supplies the entire valid proof,
            # reject a malformed stage-prefix line in either stream globally.
            for platform in ("Linux", "Windows", "macOS"):
                for malformed in (b"PIXH_TEAM_CATALOG_SMOKE_STAGE_110 malformed\n",
                                  b"PIXH_TEAM_CATALOG_SMOKE_STAGE_001\n",
                                  b"PIXH_TEAM_CATALOG_SMOKE_STAGE_\n"):
                    write([], stages, extra=malformed)
                    self.assertEqual(team_webview_launch_failure(root, platform, False, 0, marker), 209)
                    write([], stages)
                    stderr.write_bytes(encoded(stages) + malformed)
                    self.assertEqual(team_webview_launch_failure(root, platform, False, 0, marker), 209)
                write([], [1, 100, 2, *range(101, 111), 8, 9, 10])
                self.assertIsNone(team_webview_launch_failure(root, platform, False, 0, marker))
            write([1, 100, 2, *range(101, 111), 8, 9, 10], [])
            self.assertIsNone(reason())
            for split in range(1, len(stages)):
                write(stages[:split], stages[split:])
                self.assertEqual(reason(), 209)
                write(stages[split:], stages[:split])
                self.assertEqual(reason(), 209)
            write(stages, stages)
            self.assertEqual(reason(), 209)
            write(stages + [110], [])
            self.assertEqual(reason(), 211)
            write(stages[:-1], [])
            self.assertEqual(reason(), 210)
            write(stages + [83], [])
            self.assertEqual(reason(), 213)
            write([1, 2, *range(100, 110), 8, 110, 9, 10], [])
            self.assertEqual(reason(), 212)
            write(stages, [], marker_count=0)
            self.assertEqual(reason(), 204)
            write(stages, [], marker_count=2)
            self.assertEqual(reason(), 205)
            write(stages, [], extra=b"PIXH_TEAM_CATALOG_SMOKE_FAILURE_33\n")
            self.assertEqual(reason(), 208)
            write(stages, [])
            stderr.write_bytes(b"PIXH_TEAM_CATALOG_SMOKE_FAILURE_33\n")
            self.assertEqual(reason(), 208)
            write(stages, [])
            self.assertEqual(team_webview_launch_failure(root, "Linux", True, 0, marker), 200)
            self.assertEqual(team_webview_launch_failure(root, "Linux", False, 2, marker), 201)



class WindowsConsentLoaderRegressionTests(unittest.TestCase):
    def test_same_tauri_resource_is_linked_only_to_feature_test_targets(self):
        root = Path(__file__).resolve().parents[1]
        build = (root / "apps/desktop/src-tauri/build.rs").read_text(encoding="utf-8")
        # Reuse the one resource generated by tauri-build, after it has
        # succeeded. No duplicate manifest and no link flags on ordinary bins.
        resource_scope = build.split('.expect("PIXH native configuration invalid");', 1)[1]
        self.assertIn('cfg!(all(windows, target_env = "msvc"))', resource_scope)
        self.assertIn('std::env::var_os("CARGO_FEATURE_NATIVE_OS_CONSENT").is_some()', resource_scope)
        self.assertIn('std::env::var("CARGO_CFG_TARGET_OS").ok().as_deref() == Some("windows")', resource_scope)
        self.assertIn('std::env::var("CARGO_CFG_TARGET_ENV").ok().as_deref() == Some("msvc")', resource_scope)
        self.assertIn('std::env::var_os("OUT_DIR")', resource_scope)
        self.assertIn('.join("resource.lib")', resource_scope)
        self.assertIn('resource.is_absolute() && resource.is_file()', resource_scope)
        self.assertEqual(resource_scope.count("cargo:rustc-link-arg-tests="), 1)
        self.assertNotIn("cargo:rustc-link-arg-bins=", resource_scope)
        self.assertNotIn("cargo:rustc-link-arg=", resource_scope)
        self.assertNotIn("/MANIFESTDEPENDENCY", resource_scope)

    def test_static_manifest_gate_and_actual_loader_test_remain_required(self):
        root = Path(__file__).resolve().parents[1]
        script = (root / "release/windows_consent_loader_evidence.ps1").read_text(encoding="utf-8")
        self.assertIn("$manifest -ne 'common-controls-v6'", script)
        self.assertIn("throw 'consent-loader-common-controls-v6-required'", script)
        workflow = (root / ".github/workflows/runtime-rehearsal.yml").read_text(encoding="utf-8")
        start = workflow.index("- name: Compile and test private OS consent policy (no dialog invocation)")
        end = workflow.index("- name: Lint private OS consent policy", start)
        actual = workflow[start:end]
        self.assertIn("cargo test --locked -p pixh-desktop --features native-os-consent --test native_consent_policy", actual)
        self.assertNotIn("continue-on-error", actual)
