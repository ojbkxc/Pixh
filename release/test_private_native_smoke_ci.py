import contextlib
import io
from pathlib import Path
import tempfile
import unittest

from native_smoke_ci import fixed_diagnostics, MAX_LOG


class DiagnosticTests(unittest.TestCase):
    def test_reports_only_exact_numeric_markers(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "stdout.log").write_bytes(
                b"PIXH_SMOKE_STAGE_3\nuser secret\nPIXH_SMOKE_STAGE_4 injected\n"
                b"PIXH_SMOKE_FAILURE_101\nPIXH_SMOKE_STAGE_9999\n"
                b"PIXH_RUNTIME_SMOKE_STAGE_107\nPIXH_RUNTIME_SMOKE_FAILURE_45 extra\n")
            (root / "stderr.log").write_bytes(b"PIXH_SMOKE_STAGE_8\n")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                fixed_diagnostics(root)
            self.assertEqual(out.getvalue().splitlines(),
                             ["PIXH_SMOKE_STAGE_3", "PIXH_SMOKE_FAILURE_101",
                              "PIXH_RUNTIME_SMOKE_STAGE_107", "PIXH_SMOKE_STAGE_8"])

    def test_large_log_is_not_read(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "stdout.log").write_bytes(b"x" * MAX_LOG + b"\nPIXH_SMOKE_STAGE_1\n")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                fixed_diagnostics(root)
            self.assertEqual(out.getvalue(), "")
