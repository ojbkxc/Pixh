import io
from pathlib import Path
import tarfile
import tempfile
import unittest

from private_notice_resources import NoticePlan, extract_deb_notice_member, extract_nsis_notices, nsis_member_types


class NoticeExtractionTests(unittest.TestCase):
    def plan(self):
        return NoticePlan({}, {"pixh-notices/LICENSE": (3,"a"*64)}, {}, Path("unused"), "a"*64)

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
