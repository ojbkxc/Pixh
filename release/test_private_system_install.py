import hashlib
import json
from pathlib import Path
from types import SimpleNamespace
import tarfile
import tempfile
import unittest
from unittest.mock import patch

from private_system_install import deb_controls,deb_paths,guard,member_path,fresh

IDENTITY=json.loads((Path(__file__).parent/"identity.json").read_text())
SOURCE="a"*40

def item(name,kind=tarfile.REGTYPE,size=1):
    value=tarfile.TarInfo(name)
    value.type=kind
    value.size=size
    return value

class SystemInstallGuards(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root=Path(self.tmp.name).resolve()
        self.work=self.root/"fresh"
        self.work.mkdir()
        self.asset=self.work/"Pixh-1.0.1-linux-x64.deb"
        self.asset.write_bytes(b"synthetic bytes not a package")
        self.record={"sourceCommit":SOURCE,"version":"1.0.1","tag":"v1.0.1",
                     "target":"linux-x64","asset":self.asset.name,"bytes":self.asset.stat().st_size,
                     "sha256":hashlib.sha256(self.asset.read_bytes()).hexdigest()}
        self.env={"GITHUB_ACTIONS":"true","CI":"true","RUNNER_ENVIRONMENT":"github-hosted",
                  "GITHUB_REPOSITORY":"ojbkxc/Pixh","PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL":"1",
                  "RUNNER_OS":"Linux","RUNNER_ARCH":"X64","RUNNER_TEMP":str(self.root),"GITHUB_SHA":SOURCE}
        self.plan=SimpleNamespace(files={"pixh-notices/LICENSE":(1,"a"*64),
                                        "pixh-notices/rust/manifest.json":(1,"b"*64)})
    def check_guard(self,env=None):
        with patch("private_system_install.command",side_effect=[SOURCE.encode()+b"\n",b""]):
            guard(self.asset,self.record,IDENTITY,"linux-x64",self.work,env or self.env)
    def test_trusted_guard_synthetic_no_side_effect(self):
        self.check_guard()
    def test_refuse_untrusted_host(self):
        for key,value in (("RUNNER_ENVIRONMENT","self-hosted"),("GITHUB_ACTIONS","false"),
                          ("PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL","0"),("RUNNER_ARCH","ARM64")):
            with patch("private_system_install.command") as call:
                with self.assertRaises(ValueError):
                    guard(self.asset,self.record,IDENTITY,"linux-x64",self.work,dict(self.env,**{key:value}))
                call.assert_not_called()
    def test_changed_asset(self):
        self.asset.write_bytes(b"changed")
        with self.assertRaises(ValueError): self.check_guard()
    def test_existing_path(self):
        fresh(self.work/"absent")
        with self.assertRaises(ValueError): fresh(self.asset)
    def test_archive_members(self):
        for bad in ("../escape","/usr/bin/pixh","././usr/bin/pixh","usr\\bin\\pixh"):
            with self.assertRaises(ValueError): member_path(item(bad))
        with self.assertRaises(ValueError): member_path(item("usr/bin/pixh",tarfile.SYMTYPE))
        special=item("usr/bin/pixh");special.mode=0o4755
        with self.assertRaises(ValueError): member_path(special)
        with self.assertRaises(ValueError): member_path(item("usr/bin/pixh/"))
    def good_deb(self):
        return [item("usr/bin/pixh"),item("usr/share/applications/Pixh.desktop"),
                item("usr/share/icons/hicolor/32x32/apps/pixh.png"),
                item("usr/lib/Pixh/pixh-notices/LICENSE"),
                item("usr/lib/Pixh/pixh-notices/rust/manifest.json"),item("./usr/lib",tarfile.DIRTYPE)]
    def test_deb_exact_owned_payload(self):
        files,dirs=deb_paths(self.good_deb(),self.plan)
        self.assertEqual(len(files),5)
        self.assertIn("usr/bin",dirs)
        for bad in (item("etc/passwd"),item("usr/bin/bash"),item("usr/bin/pixh"),
                    item("usr/lib/Pixh/pixh-notices/extra.txt"),item("usr/share/foo",tarfile.DIRTYPE)):
            with self.assertRaises(ValueError): deb_paths(self.good_deb()+[bad],self.plan)
        with self.assertRaises(ValueError): deb_paths(self.good_deb()[1:],self.plan)
    def test_deb_no_maintainer_scripts(self):
        controls=[item("control"),item("md5sums")]
        deb_controls(controls)
        for bad in (item("postinst"),item("preinst"),item("prerm"),item("postrm"),item("control",tarfile.SYMTYPE)):
            with self.assertRaises(ValueError): deb_controls(controls+[bad])
if __name__=="__main__":
    unittest.main()
