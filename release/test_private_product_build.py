"""Only local synthetic receipts and mocked cargo; never launch or publish."""
from contextlib import closing, redirect_stdout
import io
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import private_product_build as product
import private_normal_launch as normal
import export_unsigned_release as exporter
from private_candidate import file_digest
from test_export_unsigned_release import hosted_product_env


CONTEXT = {
    "sourceCommit": "a" * 40, "sourceTree": "b" * 40,
    "runId": "123", "runAttempt": "1", "target": "linux-x64",
}
OVERLAY_SHA = "c" * 64


class ProductBuildTests(unittest.TestCase):
    def test_overlay_checkout_must_match_git_blob_on_build_and_export(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            overlay = root / product.OVERLAY
            overlay.parent.mkdir(parents=True)
            # The committed source blob is LF. Simulate an autocrlf checkout
            # by writing CRLF after commit: JSON meaning remains identical,
            # yet the exact evidence digest MUST differ and both gates refuse.
            raw = (json.dumps(product.EXPECTED_OVERLAY, indent=2) + "\n").encode("utf-8")
            crlf = raw.replace(b"\n", b"\r\n")
            self.assertNotEqual(raw, crlf)
            self.assertEqual(json.loads(raw), json.loads(crlf))
            overlay.write_bytes(raw)
            (root / ".gitattributes").write_text(
                f"/{product.OVERLAY} -text\n", encoding="utf-8", newline="\n")
            def git(*args):
                return subprocess.run(["git", "-c", "core.autocrlf=true", *args],
                    cwd=root, check=True, stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE).stdout
            git("init")
            git("add", "--", ".gitattributes", product.OVERLAY)
            git("-c", "user.name=Pixh Test", "-c", "user.email=test@example.test",
                "-c", "commit.gpgsign=false", "commit", "-m", "synthetic overlay")
            self.assertEqual(git("show", f"HEAD:{product.OVERLAY}"), raw)
            source = git("rev-parse", "HEAD").decode().strip()
            env = hosted_product_env(source, git("rev-parse", "HEAD^{tree}").decode().strip())
            (root / "release").mkdir()
            (root / "release/identity.json").write_text(json.dumps({**exporter.load_identity(),"version":"1.0.2"}), encoding="utf-8")
            with patch.object(product, "ROOT", root), patch.dict(os.environ, env, clear=False):
                self.assertEqual(product.read_overlay(), (raw.decode("utf-8"), file_digest(overlay)[1]))
                self.assertEqual(exporter.trusted_product_context(root)["overlaySha256"], file_digest(overlay)[1])
                overlay.write_bytes(crlf)
                with self.assertRaisesRegex(ValueError, "product-build-overlay-git-blob"):
                    product.read_overlay()
                # Export checks clean tracked status before reading overlay;
                # simulate the observed autocrlf clean-tree case explicitly,
                # while preserving the *real* git show HEAD raw comparison.
                real_command = exporter.command
                def clean_status(*args, **kwargs):
                    if args == ("git", "status", "--porcelain", "--untracked-files=no"):
                        return b""
                    return real_command(*args, **kwargs)
                with patch.object(exporter, "command", side_effect=clean_status):
                    with self.assertRaisesRegex(ValueError, "release-product-overlay-git-blob"):
                        exporter.trusted_product_context(root)
            self.assertEqual(git("show", f"HEAD:{product.OVERLAY}"), raw)

    def test_fixed_product_commands_and_exact_receipt(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            native = root / "pixh"
            native.write_bytes(b"baseline")
            baseline = file_digest(native)
            receipt = root / product.RECEIPT
            overlay = json.dumps(product.EXPECTED_OVERLAY)
            def cargo(argv, **kwargs):
                if argv[1] == "build":
                    native.write_bytes(b"product-feature")
            with patch.object(product, "source_context", return_value=CONTEXT), \
                 patch.object(product, "read_overlay", return_value=(overlay, OVERLAY_SHA)), \
                 patch.object(product, "receipt_path", return_value=receipt), \
                 patch.object(product, "native_path", return_value=native), \
                 patch.object(product, "assert_arch"), \
                 patch.object(product.subprocess, "run", side_effect=cargo) as run, \
                 patch.object(product.os, "environ", {}), \
                 patch("sys.argv", ["private_product_build.py", "--platform", "linux-x64"]), \
                 redirect_stdout(io.StringIO()):
                product.main()
                calls = run.call_args_list
                expected = ["--locked", "-p", "pixh-desktop", "--features", product.FEATURES]
                self.assertEqual([call.args[0] for call in calls], [
                    ["cargo", "clippy", *expected, "--all-targets", "--", "-D", "warnings"],
                    ["cargo", "test", *expected, "--all-targets"],
                    ["cargo", "build", *expected, "--release", "--bin", "pixh"],
                ])
                self.assertTrue(all(call.kwargs["env"]["TAURI_CONFIG"] == overlay
                                    and call.kwargs["check"] is True for call in calls))
                actual = product.verify_product_build("linux-x64", native,
                    CONTEXT["sourceCommit"], CONTEXT["sourceTree"], file_digest(native))
                self.assertEqual(actual["baselineNativeSha256"], baseline[1])
                self.assertEqual(actual["nativeSha256"], file_digest(native)[1])
                self.assertEqual(actual["features"], product.FEATURES)
                self.assertEqual(json.loads(receipt.read_bytes()), actual)
                with self.assertRaisesRegex(ValueError, "receipt-exists"):
                    product.main()
                self.assertEqual(run.call_count, 3)

    def test_refuse_wrong_receipt_or_unchanged_binary(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            native = root / "pixh"
            native.write_bytes(b"product-feature")
            digest = file_digest(native)
            receipt = root / product.RECEIPT
            baseline = "d" * 64
            record = product.build_record(CONTEXT, OVERLAY_SHA, baseline, digest)
            with patch.object(product, "source_context", return_value=CONTEXT), \
                 patch.object(product, "read_overlay", return_value=("overlay", OVERLAY_SHA)), \
                 patch.object(product, "receipt_path", return_value=receipt), \
                 patch.object(product, "native_path", return_value=native):
                for field, value in (("sourceCommit", "e" * 40), ("sourceTree", "e" * 40),
                    ("runId", "124"), ("runAttempt", "2"), ("target", "windows-x64"),
                    ("features", "tauri/custom-protocol"), ("overlaySha256", "e" * 64),
                    ("nativeSha256", "e" * 64), ("nativeBytes", digest[0]+1),
                    ("baselineNativeSha256", digest[1]), ("schemaVersion", True)):
                    with self.subTest(field=field):
                        altered = dict(record)
                        altered[field] = value
                        receipt.write_text(json.dumps(altered))
                        with self.assertRaises(ValueError):
                            product.verify_product_build("linux-x64", native,
                                CONTEXT["sourceCommit"], CONTEXT["sourceTree"], digest)
                receipt.write_text(json.dumps(record))
                native.write_bytes(b"different")
                with self.assertRaisesRegex(ValueError, "candidate-binary"):
                    product.verify_product_build("linux-x64", native,
                        CONTEXT["sourceCommit"], CONTEXT["sourceTree"], digest)
                with self.assertRaisesRegex(ValueError, "output-not-distinct"):
                    product.build_record(CONTEXT, OVERLAY_SHA, digest[1], digest)

    def test_product_startup_checks_real_durable_no_optin(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            profile = root / "profile-v1"
            profile.mkdir()
            db = profile / "catalog-v2.sqlite3"
            with closing(sqlite3.connect(db)) as conn, conn:
                conn.execute("PRAGMA application_id=0x50495848")
                conn.execute("PRAGMA user_version=2")
            normal.verify_product_startup_disabled(root)
            for suffix in ("", "-wal", "-shm", "-journal"):
                path = profile / ("provider-profiles-v1.sqlite3" + suffix)
                path.touch()
                with self.assertRaisesRegex(ValueError, "provider-metadata"):
                    normal.verify_product_startup_disabled(root)
                path.unlink()
            with closing(sqlite3.connect(db)) as conn, conn:
                conn.execute("PRAGMA user_version=3")
            with self.assertRaisesRegex(ValueError, "catalog-migrated"):
                normal.verify_product_startup_disabled(root)


if __name__ == "__main__":
    unittest.main()
