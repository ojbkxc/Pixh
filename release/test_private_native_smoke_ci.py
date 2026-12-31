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
