import contextlib
import io
from pathlib import Path
import tempfile
import unittest

from native_smoke_ci import fixed_diagnostics, MAX_LOG, MODES, team_webview_receipt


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
