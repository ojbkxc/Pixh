import io
import json
import subprocess
import sys
from types import SimpleNamespace
from unittest.mock import patch
from pathlib import Path
import tarfile
import tempfile
import unittest

from private_notice_resources import (NoticePlan, extract_deb_notice_member, extract_nsis_notices,
    nsis_member_types, verifier_refusal, audit, prepare_notice_resources, verify_notice_readback)


class NoticeExtractionTests(unittest.TestCase):
    def plan(self):
        return NoticePlan({}, {"pixh-notices/LICENSE": (3,"a"*64)}, {}, Path("unused"), "a"*64)

    def test_real_tracked_notice_source_stage_on_native_filesystem(self):
        # This runs on the Windows native matrix with the actual tracked source
        # lock/notices and a real copy/reopen on NTFS, not a fake Windows flag.
        source=Path(__file__).resolve().parent.parent
        platform={"win32":"windows","darwin":"macos"}.get(sys.platform,"linux")
        with tempfile.TemporaryDirectory() as tmp:
            stage=Path(tmp).resolve()/"notice-stage"
            plan=prepare_notice_resources(source,stage,platform)
            result=verify_notice_readback(stage,plan,platform)
            self.assertEqual(result["inventorySha256"],plan.inventory_sha256)
            self.assertEqual(result["files"],len(plan.files))
            self.assertTrue(result["projectLicenseVerified"])
            self.assertFalse(result["licenseComplianceVerified"])
            # Actual installed NSIS resource root includes executables outside
            # the notice tree. They are read as bytes, never launched here.
            # Windows path lstat synthesizes execute bits for .exe names while
            # fstat does not; the native filesystem must still pass exact readback.
            (stage/"pixh.exe").write_bytes(b"MZ synthetic bytes, not an executable")
            (stage/"uninstall.EXE").write_bytes(b"MZ synthetic uninstall bytes")
            (stage/"test.dll").write_bytes(b"MZ synthetic library bytes")
            installed_shape=verify_notice_readback(stage,plan,platform)
            self.assertEqual(installed_shape,result)

    def test_verifier_refusal_reports_only_fixed_bounded_code(self):
        good={"status":"refused","code":"candidate-file-opened-state-mismatch",
              "licenseComplianceVerified":False}
        self.assertEqual(verifier_refusal(json.dumps(good).encode()),good["code"])
        for field in ("dev","ino","mode","nlink","size","mtime","birthtime","attributes"):
            code="candidate-file-opened-"+field+"-mismatch"
            self.assertEqual(verifier_refusal(json.dumps(dict(good,code=code)).encode()),code)
        sentinel="SYNTHETIC-DO-NOT-LOG"
        for raw in (b"bad json "+sentinel.encode(), b"x"*4097,
                    json.dumps(dict(good,code=sentinel)).encode(),
                    json.dumps(dict(good,extra=sentinel)).encode(),
                    json.dumps(dict(good,licenseComplianceVerified=True)).encode()):
            with self.subTest(raw_size=len(raw)):
                self.assertEqual(verifier_refusal(raw),"notice-verifier-unavailable")
        with tempfile.TemporaryDirectory() as tmp, patch(
                "private_notice_resources.subprocess.run",
                return_value=SimpleNamespace(returncode=1,stdout=json.dumps(good).encode(),
                                             stderr=sentinel.encode())):
            plan=NoticePlan({}, {}, {"license":"a"*64}, Path("unused"), "b"*64)
            with self.assertRaisesRegex(ValueError,
                    "notice-verifier-refused:candidate-file-opened-state-mismatch") as error:
                audit(Path(tmp),plan,"windows")
            self.assertNotIn(sentinel,str(error.exception))

    def test_deb_notice_member_exact_bytes_and_duplicate_refusal(self):
        plan=self.plan()
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)
            payload=io.BytesIO()
            with tarfile.open(fileobj=payload,mode="w") as tar:
                info=tarfile.TarInfo("./usr/lib/Pixh/pixh-notices/LICENSE")
                info.size=3
                tar.addfile(info,io.BytesIO(b"MIT"))
            payload.seek(0)
            seen=set()
            with tarfile.open(fileobj=payload) as tar:
                item=tar.next()
                extract_deb_notice_member(tar,item,root,plan,seen)
                self.assertEqual((root/"pixh-notices/LICENSE").read_bytes(),b"MIT")
                self.assertEqual(seen,{"pixh-notices/LICENSE"})
                with self.assertRaises(ValueError):
                    extract_deb_notice_member(tar,item,root,plan,seen)

    def test_deb_unexpected_notice_link_refused(self):
        info=tarfile.TarInfo("usr/lib/Pixh/pixh-notices/LICENSE")
        info.type=tarfile.SYMTYPE
        info.linkname="/etc/passwd"
        with self.assertRaises(ValueError):
            extract_deb_notice_member(None,info,Path("unused"),self.plan(),set())

    def test_deb_linked_ancestor_and_alias_refused(self):
        for path in ("usr/lib/Pixh","././usr/lib/Pixh/pixh-notices/LICENSE","usr/lib/Pixh/a/../pixh-notices/LICENSE","/usr/lib/Pixh/pixh-notices/LICENSE"):
            info=tarfile.TarInfo(path)
            info.type=tarfile.SYMTYPE
            info.linkname="elsewhere"
            with self.assertRaises(ValueError):
                extract_deb_notice_member(None,info,Path("unused"),self.plan(),set())

    def test_nsis_reported_link_or_directory_file_refused(self):
        path="pixh-notices/LICENSE"
        def forbidden(*args):
            self.fail("extractor should not run on linked member")
        for attributes in ("Symbolic Link = other","Hard Link = other","Folder = +"):
            types=nsis_member_types(f"Path = {path}\n{attributes}\n")
            with self.assertRaises(ValueError):
                extract_nsis_notices("7z",Path("unused"),[path],Path("unused"),self.plan(),forbidden,types)

    def test_nsis_missing_or_extra_notice_refused_before_extractor(self):
        def forbidden(*args):
            self.fail("extractor should not run on wrong member inventory")
        for members in ([],["pixh-notices/LICENSE","$INSTDIR/pixh-notices/LICENSE"],
                        ["pixh-notices/LICENSE","pixh-notices/../unexpected"]):
            with self.assertRaises(ValueError):
                extract_nsis_notices("7z",Path("unused"),members,Path("unused"),self.plan(),forbidden)


if __name__=="__main__":
    unittest.main()
