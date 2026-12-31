"""Fixed local archive tests; no access to network, Cargo config, or user data."""
import hashlib
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import rust_dependency_notices as audit


class InventoryTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.cache = self.root / "cache"
        self.cache.mkdir()
        self.lock = self.root / "Cargo.lock"
        self.output = self.root / "result"

    def package(self, name="fixture", version="1.0.0", notices=None,
                extra=(), declared_file=None, metadata_name=None):
        path = self.cache / f"{name}-{version}.crate"
        prefix = f"{name}-{version}/"
        meta = f'[package]\nname="{metadata_name or name}"\nversion="{version}"\nlicense="MIT"\n'
        if declared_file:
            meta += f'license-file="{declared_file}"\n'
        files = {"Cargo.toml": meta.encode(), **(notices or {})}
        with tarfile.open(path, "w:gz") as a:
            for filename, data in files.items():
                info = tarfile.TarInfo(prefix + filename)
                info.size = len(data)
                a.addfile(info, io.BytesIO(data))
            for info, data in extra:
                a.addfile(info, io.BytesIO(data) if data is not None else None)
        return name, version, hashlib.sha256(path.read_bytes()).hexdigest()

    def write_lock(self, *packages, source=audit.SOURCE):
        # The application itself is not a third-party archive.
        lines = ['version = 4', '[[package]]', 'name="pixh"', 'version="0.1.0"']
        for name, version, checksum in packages:
            lines.extend(['[[package]]', f'name="{name}"', f'version="{version}"',
                          f'source="{source}"', f'checksum="{checksum}"'])
        self.lock.write_text("\n".join(lines) + "\n", encoding="utf8")

    def test_dedup_original_bytes_and_metadata(self):
        data = b"\xef\xbb\xbfOriginal notice\r\n"
        p = self.package("first", notices={"LICENSE-MIT": data})
        q = self.package("second", notices={"nested/custom.txt": data, "NOTICE": data},
                         declared_file="nested/custom.txt")
        self.write_lock(q, p)
        manifest, texts = audit.build_inventory(self.lock, self.cache)
        self.assertEqual([p["package"] for p in manifest["packages"]], ["first", "second"])
        self.assertEqual(list(texts.values()), [data])
        self.assertEqual(manifest["packages"][1]["declaredLicenseFile"], "nested/custom.txt")
        self.assertEqual(len(manifest["packages"][1]["notices"]), 2)
        audit.write_inventory(self.output, manifest, texts)
        self.assertEqual(next((self.output / "texts").iterdir()).read_bytes(), data)
        self.assertFalse(json.loads((self.output / "manifest.json").read_text())["licenseComplianceVerified"])
        self.assertEqual(audit.main(["--lock", str(self.lock), "--cache", str(self.cache), "--output", str(self.output)]), 1)

    def test_two_cache_roots_without_copying_existing_archives(self):
        p = self.package("first", notices={"LICENSE": b"first"})
        q = self.package("second", notices={"NOTICE": b"second"})
        other = self.root / "other"
        other.mkdir()
        (self.cache / "second-1.0.0.crate").rename(other / "second-1.0.0.crate")
        self.write_lock(p, q)
        manifest, texts = audit.build_inventory(self.lock, [self.cache, other])
        self.assertEqual(len(manifest["packages"]), 2)
        self.assertEqual(set(texts.values()), {b"first", b"second"})
        self.assertFalse((self.cache / "second-1.0.0.crate").exists())

    def test_missing_notice_truthful_result(self):
        self.write_lock(self.package())
        rc = audit.main(["--lock", str(self.lock), "--cache", str(self.cache), "--output", str(self.output)])
        self.assertEqual(rc, 2)
        manifest = json.loads((self.output / "manifest.json").read_text())
        self.assertEqual(manifest["missingOriginalNotices"], [{"package": "fixture", "version": "1.0.0"}])
        self.assertFalse(manifest["licenseComplianceVerified"])

    def test_checksum_mismatch_and_missing_archive(self):
        p = self.package(notices={"LICENSE": b"Notice"})
        self.write_lock((p[0], p[1], "0" * 64))
        with self.assertRaisesRegex(audit.AuditError, "archive-checksum"):
            audit.build_inventory(self.lock, self.cache)
        self.write_lock(("nonexistent", "1.0.0", "0" * 64))
        with self.assertRaisesRegex(audit.AuditError, "missing-archive"):
            audit.build_inventory(self.lock, self.cache)
        self.assertFalse(self.output.exists())

    def test_private_registry_and_duplicate_lock_refused(self):
        p = self.package()
        self.write_lock(p, source="git+https://invalid.example/repo")
        with self.assertRaisesRegex(audit.AuditError, "unsupported-registry"):
            audit.build_inventory(self.lock, self.cache)
        self.write_lock(p, p)
        with self.assertRaisesRegex(audit.AuditError, "duplicate-lock"):
            audit.build_inventory(self.lock, self.cache)

    def test_archive_path_traversal_and_duplicate(self):
        for member in ("fixture-1.0.0/../LICENSE", "/LICENSE", "fixture-1.0.0/LICENSE:stream", "fixture-1.0.0/Cargo.toml"):
            with self.subTest(member=member):
                m = tarfile.TarInfo(member)
                m.size = 1
                self.write_lock(self.package(extra=[(m, b"x")]))
                with self.assertRaises(audit.AuditError):
                    audit.build_inventory(self.lock, self.cache)

    def test_links_and_spoofed_metadata_refused(self):
        for kind in (tarfile.SYMTYPE, tarfile.LNKTYPE):
            info = tarfile.TarInfo("fixture-1.0.0/LICENSE")
            info.type, info.linkname = kind, "outside"
            self.write_lock(self.package(extra=[(info, None)]))
            with self.assertRaisesRegex(audit.AuditError, "unsupported-archive-member"):
                audit.build_inventory(self.lock, self.cache)
        self.write_lock(self.package(metadata_name="wrong"))
        with self.assertRaisesRegex(audit.AuditError, "archive-package-identity"):
            audit.build_inventory(self.lock, self.cache)

    def test_declared_file_missing_and_binary_notices_refused(self):
        self.write_lock(self.package(declared_file="CUSTOM"))
        with self.assertRaisesRegex(audit.AuditError, "declared-license-file-missing"):
            audit.build_inventory(self.lock, self.cache)
        self.write_lock(self.package(notices={"LICENSE": b"\x00binary"}))
        with self.assertRaisesRegex(audit.AuditError, "non-text-notice"):
            audit.build_inventory(self.lock, self.cache)

    def test_bounds_on_inflated_archive_notice_and_manifest(self):
        self.write_lock(self.package(notices={"LICENSE": b"notice"}))
        for constant, maximum in (("MAX_INFLATED", 32), ("MAX_NOTICE", 2), ("MAX_PACKAGE_NOTICE_BYTES", 3)):
            with self.subTest(constant=constant), patch.object(audit, constant, maximum):
                with self.assertRaises(audit.AuditError):
                    audit.build_inventory(self.lock, self.cache)
        manifest, texts = audit.build_inventory(self.lock, self.cache)
        with patch.object(audit, "MAX_MANIFEST", 3):
            with self.assertRaisesRegex(audit.AuditError, "manifest-size"):
                audit.write_inventory(self.output, manifest, texts)
        self.assertFalse(self.output.exists())

    def test_symlink_output_parent_refused(self):
        self.write_lock(self.package(notices={"LICENSE": b"text"}))
        manifest, texts = audit.build_inventory(self.lock, self.cache)
        target = self.root / "target"
        target.mkdir()
        alias = self.root / "alias"
        try:
            alias.symlink_to(target, target_is_directory=True)
        except OSError:
            self.skipTest("symlink creation unavailable")
        with self.assertRaisesRegex(audit.AuditError, "redirected-output-parent"):
            audit.write_inventory(alias / "out", manifest, texts)
        self.assertFalse((target / "out").exists())


if __name__ == "__main__":
    unittest.main()
