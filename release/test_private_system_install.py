import ast
import hashlib
import json
from pathlib import Path
from types import SimpleNamespace
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import private_system_install as system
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
        self.asset=self.work/f"Pixh-{IDENTITY['version']}-linux-x64.deb"
        self.asset.write_bytes(b"synthetic bytes not a package")
        self.record={"sourceCommit":SOURCE,"version":IDENTITY["version"],"tag":"v"+IDENTITY["version"],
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
class InstalledProductStartupTests(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root=Path(self.tmp.name).resolve()
        self.native=self.root/"pixh"
        self.native.write_bytes(b"synthetic native fixture")
        self.expected=system.file_digest(self.native)
        self.notices={"inventorySha256":"c"*64}
        self.extracted={"scope":"private-extracted-normal-executable",
            **{k:True for k in ("normalBinaryExecution","normalWindowObserved",
                "normalExitVerified","profileReopenVerified","profileRemoved")}}
        self.product={"productStartupNoMigration":True,"productStartupNoProviderMetadata":True}
        self.installed={**self.extracted,"scope":"system-installed-normal-executable"}
        self.installed_product={**self.installed,**self.product,
                                "nativeBytes":self.expected[0],"nativeSha256":self.expected[1]}

    def test_installed_normal_launch_requires_exact_binary_and_product_flags(self):
        for enabled in (False,True):
            with self.subTest(enabled=enabled):
                proof={**self.installed,**(self.product if enabled else {})}
                with patch.object(system,"assert_arch") as arch, \
                     patch.object(system,"verify_notice_readback",return_value=self.notices), \
                     patch.object(system,"verify_normal_launch",return_value=proof) as launch:
                    self.assertEqual(system.installed_proof(self.native,self.root,"linux-x64",
                        self.root,IDENTITY,self.expected,None,product_runtime=enabled),
                        (self.notices,self.installed_product if enabled else proof))
                    arch.assert_called_once_with(self.native,"linux-x64")
                    launch.assert_called_once_with(self.native,"linux-x64",self.root,IDENTITY,
                        self.expected,installed=True,product_runtime=enabled)
                with patch.object(system,"verify_normal_launch") as launch:
                    with self.assertRaisesRegex(ValueError,"installed-native-byte-mismatch"):
                        system.installed_proof(self.native,self.root,"linux-x64",self.root,
                            IDENTITY,(self.expected[0],"a"*64),None,product_runtime=enabled)
                    launch.assert_not_called()
        for proof in (self.installed,{**self.installed,"productStartupNoMigration":True},
                      {**self.installed,**self.product,"productStartupNoProviderMetadata":False}):
            with patch.object(system,"assert_arch"), \
                 patch.object(system,"verify_notice_readback",return_value=self.notices), \
                 patch.object(system,"verify_normal_launch",return_value=proof):
                with self.assertRaisesRegex(ValueError,"system-install-product-proof"):
                    system.installed_proof(self.native,self.root,"linux-x64",self.root,
                        IDENTITY,self.expected,None,product_runtime=True)

        with patch.object(system,"assert_arch"), \
             patch.object(system,"verify_notice_readback",return_value=self.notices), \
             patch.object(system,"verify_normal_launch",return_value={**self.installed,**self.product}):
            with self.assertRaisesRegex(ValueError,"system-install-product-proof"):
                system.installed_proof(self.native,self.root,"linux-x64",self.root,
                    IDENTITY,self.expected,None,product_runtime=False)
        with patch.object(system,"verify_normal_launch") as launch:
            with self.assertRaisesRegex(ValueError,"system-install-product-proof"):
                system.installed_proof(self.native,self.root,"linux-x64",self.root,
                    IDENTITY,self.expected,None,product_runtime=1)
            launch.assert_not_called()

        def mutated_after_launch(*args,**kwargs):
            self.native.write_bytes(b"changed after launch")
            return {**self.installed,**self.product}
        with patch.object(system,"assert_arch"), \
             patch.object(system,"verify_notice_readback",return_value=self.notices), \
             patch.object(system,"verify_normal_launch",side_effect=mutated_after_launch):
            with self.assertRaisesRegex(ValueError,"installed-native-byte-changed"):
                system.installed_proof(self.native,self.root,"linux-x64",self.root,
                    IDENTITY,self.expected,None,product_runtime=True)

    def prepared(self,platform,index=0):
        work=self.root/(platform+str(index));work.mkdir()
        asset=work/"synthetic-installer";asset.write_bytes(b"synthetic package fixture")
        size,digest=system.file_digest(asset)
        record={"sourceCommit":SOURCE,"target":platform,"bytes":size,"sha256":digest}
        extracted=work/"Pixh.app"/"Contents"/"MacOS"/"pixh" if platform.startswith("macos-") else work/"pixh"
        return work,asset,record,extracted

    def test_explicit_product_flag_and_installed_proof_all_platforms(self):
        for platform,adapter in (("linux-x64","install_deb"),("windows-x64","install_windows"),
                ("macos-x64","install_mac"),("macos-arm64","install_mac")):
            with self.subTest(platform=platform):
                work,asset,record,extracted=self.prepared(platform)
                with patch.object(system,adapter,return_value=(self.notices,self.installed_product)) as install:
                    receipt=system._install_after_verified_guard(asset,record,IDENTITY,platform,
                        work,self.expected,None,extracted,{**self.extracted,**self.product},product_runtime=True)
                    self.assertIs(install.call_args.kwargs["product_runtime"],True)
                    self.assertEqual(receipt["sourceCommit"],SOURCE)
                    self.assertEqual(receipt["assetSha256"],record["sha256"])
                    self.assertTrue(receipt["normalLaunch"]["productStartupNoMigration"])
                    self.assertTrue(receipt["normalLaunch"]["productStartupNoProviderMetadata"])
                    self.assertEqual(receipt["normalLaunch"]["nativeSha256"],self.expected[1])
                    self.assertEqual(receipt["normalLaunch"]["nativeBytes"],self.expected[0])
        work,asset,record,extracted=self.prepared("linux-x64",1)
        with patch.object(system,"install_deb",return_value=(self.notices,self.installed)) as install:
            receipt=system._install_after_verified_guard(asset,record,IDENTITY,"linux-x64",work,
                self.expected,None,extracted,self.extracted)
            self.assertIs(install.call_args.kwargs["product_runtime"],False)
            self.assertNotIn("productStartupNoMigration",receipt["normalLaunch"])

    def test_product_intent_mismatch_refuses_before_installer_and_after_launch(self):
        malformed=[
            (True,self.extracted),
            (True,{**self.extracted,"productStartupNoMigration":True}),
            (True,{**self.extracted,**self.product,"productStartupNoProviderMetadata":False}),
            (False,{**self.extracted,**self.product}),
            (False,{**self.extracted,"productStartupNoMigration":False}),
            (1,{**self.extracted,**self.product}),
        ]
        for i,(enabled,proof) in enumerate(malformed):
            work,asset,record,extracted=self.prepared("linux-x64",i)
            with self.subTest(i=i), patch.object(system,"install_deb") as install:
                with self.assertRaisesRegex(ValueError,"system-install-product-proof"):
                    system._install_after_verified_guard(asset,record,IDENTITY,"linux-x64",work,
                        self.expected,None,extracted,proof,product_runtime=enabled)
                install.assert_not_called()
                self.assertFalse((work/"system-install-launch").exists())
        work,asset,record,extracted=self.prepared("linux-x64",99)
        with patch.object(system,"install_deb",return_value=(self.notices,self.installed)):
            with self.assertRaisesRegex(ValueError,"system-install-product-proof"):
                system._install_after_verified_guard(asset,record,IDENTITY,"linux-x64",work,
                    self.expected,None,extracted,{**self.extracted,**self.product},product_runtime=True)

        work,asset,record,extracted=self.prepared("linux-x64",100)
        with patch.object(system,"install_deb",return_value=(self.notices,
                {**self.installed_product,"nativeSha256":"a"*64})):
            with self.assertRaisesRegex(ValueError,"system-install-product-native-binding"):
                system._install_after_verified_guard(asset,record,IDENTITY,"linux-x64",work,
                    self.expected,None,extracted,{**self.extracted,**self.product},product_runtime=True)

    def test_candidate_passes_only_validated_product_intent(self):
        source=(Path(__file__).parent/"private_candidate.py").read_text(encoding="utf-8")
        tree=ast.parse(source)
        calls=[node for node in ast.walk(tree) if isinstance(node,ast.Call)
                and isinstance(node.func,ast.Name) and node.func.id=="verify_system_install"]
        self.assertEqual(len(calls),1)
        product_kw=[kw.value for kw in calls[0].keywords if kw.arg=="product_runtime"]
        self.assertEqual(len(product_kw),1)
        self.assertEqual(ast.unparse(product_kw[0]),"product is not None")
        self.assertIn("product = verify_product_build(platform, native, source, tree, before)",source)
        self.assertLess(source.index('candidate_receipt["nativeProductBuild"] = product'),
                        source.index("installed = verify_system_install("))
        self.assertLess(source.index("installed = verify_system_install("),
                        source.index('launch["nativeProductBuild"] = product'))
        self.assertIn('(launch.get("nativeBytes"),launch.get("nativeSha256"))==before',source)

        adapters=ast.parse((Path(__file__).parent/"private_system_install.py").read_text(encoding="utf-8"))
        for adapter in ("install_deb","install_windows","install_mac"):
            function=next(node for node in adapters.body if isinstance(node,ast.FunctionDef) and node.name==adapter)
            calls=[node for node in ast.walk(function) if isinstance(node,ast.Call)
                    and isinstance(node.func,ast.Name) and node.func.id=="installed_proof"]
            self.assertEqual(len(calls),1)
            self.assertEqual([ast.unparse(kw.value) for kw in calls[0].keywords
                              if kw.arg=="product_runtime"],["product_runtime"])



if __name__=="__main__":
    unittest.main()
