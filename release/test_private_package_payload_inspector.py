"""Offline coverage of common package inspection with two provenance modes."""
import hashlib
import plistlib
import shutil
from pathlib import Path
import tempfile
import unittest
from unittest import mock

import private_candidate as candidate
import public_release_audit_install as public


class PackagePayloadInspectorTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.work = Path(self.tmp.name)
        self.artifact = self.work / "fixture"
        self.payload = self.work / "pixh"
        self.payload.write_bytes(b"synthetic-payload")
        self.digest = (self.payload.stat().st_size,
                       hashlib.sha256(self.payload.read_bytes()).hexdigest())
        self.identity = {"version": "1.0.1"}
        self.plan = object()
        self.notices = {"inventorySha256": public.NOTICE, "projectLicenseVerified": True,
                        "licenseComplianceVerified": False}
        self.deb = self.enterContext(mock.patch.object(candidate, "inspect_deb", return_value=self.payload))
        self.nsis = self.enterContext(mock.patch.object(candidate, "inspect_nsis", return_value=(self.payload,self.notices)))
        self.dmg = self.enterContext(mock.patch.object(candidate, "inspect_dmg", return_value=(self.payload,self.notices)))
        self.readback = self.enterContext(mock.patch.object(candidate, "verify_notice_readback", return_value=self.notices))
        self.arch = self.enterContext(mock.patch.object(candidate, "assert_arch"))

    def inspect(self, target, **kwargs):
        return candidate.inspect_package_payload(self.artifact,self.work,self.identity,target,self.plan,**kwargs)

    def reset_adapters(self):
        for adapter in (self.deb,self.nsis,self.dmg,self.readback,self.arch):
            adapter.reset_mock()

    def test_each_target_each_mode_keeps_expected_digest_and_notice_readback(self):
        for target, (_,_,_,bundle) in candidate.POLICY.items():
            for exact in (True,False):
                with self.subTest(target=target,exact=exact):
                    self.reset_adapters()
                    options = ({"expected_digest":self.digest} if exact else
                               {"published_native_sha":self.digest[1]})
                    result = self.inspect(target,copy_app=True,**options)
                    self.assertEqual(result,(self.payload,self.digest,self.notices))
                    if bundle=="deb":
                        self.deb.assert_called_once_with(self.artifact,self.work,"1.0.1",self.plan)
                        self.readback.assert_called_once_with(self.work/"notice-readback",self.plan,"linux")
                        self.nsis.assert_not_called()
                        self.dmg.assert_not_called()
                    elif bundle=="nsis":
                        self.nsis.assert_called_once_with(self.artifact,self.work,self.plan)
                        self.readback.assert_not_called()
                        self.deb.assert_not_called()
                        self.dmg.assert_not_called()
                    else:
                        self.dmg.assert_called_once_with(self.artifact,self.work,self.identity,target,
                            self.digest if exact else None,True,self.plan,
                            published_native_sha=None if exact else self.digest[1])
                        self.readback.assert_not_called()
                        self.deb.assert_not_called()
                        self.nsis.assert_not_called()
                    # The exact DMG adapter verifies architecture in the mounted
                    # image itself, while public SHA-only checks the copy again.
                    if exact and bundle=="dmg":
                        self.arch.assert_not_called()
                    else:
                        self.arch.assert_called_once_with(self.payload,target)

    def test_private_macos_no_copy_does_not_require_detached_path(self):
        for target in ("macos-x64","macos-arm64"):
            self.dmg.reset_mock()
            self.dmg.return_value = (None,self.notices)
            result = self.inspect(target,expected_digest=self.digest,copy_app=False)
            self.assertEqual(result,(None,self.digest,self.notices))
            self.dmg.assert_called_once_with(self.artifact,self.work,self.identity,target,
                              self.digest,False,self.plan,published_native_sha=None)
            self.arch.assert_not_called()

    def test_missing_or_ambiguous_digest_and_public_no_copy_refused_before_extraction(self):
        for target, options in (
            ("windows-x64",{}),
            ("linux-x64",{"expected_digest":self.digest,"published_native_sha":self.digest[1]}),
            ("macos-x64",{"published_native_sha":"not-a-digest","copy_app":True}),
            ("macos-arm64",{"published_native_sha":self.digest[1],"copy_app":False}),
            ("unknown-target",{"expected_digest":self.digest}),
            ("linux-x64",{"expected_digest":(True,self.digest[1])}),
        ):
            with self.subTest(target=target,options=options), self.assertRaises(ValueError):
                self.inspect(target,**options)
        for adapter in (self.deb,self.nsis,self.dmg,self.readback,self.arch):
            adapter.assert_not_called()

    def test_bad_arch_or_digest_refused_in_both_modes(self):
        # Non-Mac exact payload checks run outside the adapters. Mac exact
        # calls the same inspect_dmg as before and refuses its failed digest.
        for target in candidate.POLICY:
            with self.subTest(target=target,mode="public"):
                with self.assertRaisesRegex(ValueError,"public-audit-native-digest"):
                    self.inspect(target,published_native_sha="f"*64,copy_app=True)
            if target.startswith("macos-"):
                with mock.patch.object(candidate,"inspect_dmg",side_effect=ValueError("dmg-native-byte-mismatch")):
                    with self.assertRaisesRegex(ValueError,"dmg-native-byte-mismatch"):
                        self.inspect(target,expected_digest=(1,"f"*64),copy_app=True)
            else:
                with self.assertRaisesRegex(ValueError,"payload-byte-mismatch"):
                    self.inspect(target,expected_digest=(1,"f"*64),copy_app=True)
        self.arch.side_effect = ValueError("wrong-architecture")
        for target in candidate.POLICY:
            with self.subTest(target=target,mode="public"), self.assertRaisesRegex(ValueError,"wrong-architecture"):
                self.inspect(target,published_native_sha=self.digest[1],copy_app=True)
            if not target.startswith("macos-"):
                with self.subTest(target=target,mode="exact"), self.assertRaisesRegex(ValueError,"wrong-architecture"):
                    self.inspect(target,expected_digest=self.digest,copy_app=True)
        self.arch.side_effect = None

    def test_public_wrapper_independently_requires_historical_notice_scope(self):
        asset = {"nativeSha256":self.digest[1]}
        result = public.extract_public(self.artifact,"linux-x64",self.work,self.identity,self.plan,asset)
        self.assertEqual(result,(self.payload,self.digest,self.notices))
        for changed in (
            {"inventorySha256":"0"*64},
            {"projectLicenseVerified":False},
            {"licenseComplianceVerified":True},
        ):
            self.readback.return_value = dict(self.notices,**changed)
            with self.subTest(changed=changed), self.assertRaisesRegex(ValueError,"public-audit-notice-readback"):
                public.extract_public(self.artifact,"linux-x64",self.work,self.identity,self.plan,asset)


class MacMountedInspectorTests(unittest.TestCase):
    def test_actual_inspector_mock_mount_copy_modes_and_negative_digests(self):
        payload = b"synthetic native"
        digest = (len(payload),hashlib.sha256(payload).hexdigest())
        identity = {"appIdentifier":"com.ojbkxc.pixh","version":"1.0.1"}
        notices = {"inventorySha256":public.NOTICE, "projectLicenseVerified":True}
        for target in ("macos-x64","macos-arm64"):
            for expectation,copy_app,success in (
                ({"expected_digest":digest},False,True),
                ({"expected_digest":digest},True,True),
                ({"published_native_sha":digest[1]},True,True),
                ({"expected_digest":(digest[0]+1,digest[1])},False,False),
                ({"published_native_sha":"0"*64},True,False),
            ):
                with self.subTest(target=target,expectation=expectation,copy=copy_app), tempfile.TemporaryDirectory() as tmp:
                    work = Path(tmp)
                    artifact = work/"fixture.dmg"
                    artifact.write_bytes(b"synthetic-not-a-dmg")
                    commands = []
                    def fixture_command(*args,**kwargs):
                        commands.append(args)
                        if args[:2] == ("hdiutil","attach"):
                            self.assertIn("-readonly",args)
                            contents = Path(args[args.index("-mountpoint")+1])/"Pixh.app/Contents"
                            (contents/"MacOS").mkdir(parents=True)
                            (contents/"MacOS/pixh").write_bytes(payload)
                            (contents/"Info.plist").write_bytes(plistlib.dumps({
                                "CFBundleIdentifier":identity["appIdentifier"],
                                "CFBundleShortVersionString":identity["version"],
                                "CFBundleExecutable":"pixh"}))
                        elif args[:2] == ("hdiutil","detach"):
                            pass
                        elif args[0] == "ditto":
                            shutil.copytree(args[1],args[2])
                        else:
                            raise AssertionError("unexpected fixture command")
                        return b""
                    with mock.patch.object(candidate,"command",side_effect=fixture_command), \
                         mock.patch.object(candidate,"assert_arch") as verify_arch, \
                         mock.patch.object(candidate,"verify_notice_readback",return_value=notices) as verify_notices:
                        if success:
                            result = candidate.inspect_package_payload(artifact,work,identity,target,object(),
                                        copy_app=copy_app,**expectation)
                            expected_path = work/"Pixh.app/Contents/MacOS/pixh" if copy_app else None
                            self.assertEqual(result,(expected_path,digest,notices))
                            self.assertEqual(verify_notices.call_count,2 if copy_app else 1)
                            self.assertEqual(verify_arch.call_count,2 if "published_native_sha" in expectation else 1)
                        else:
                            with self.assertRaisesRegex(ValueError,"dmg-native-byte-mismatch"):
                                candidate.inspect_package_payload(artifact,work,identity,target,object(),
                                    copy_app=copy_app,**expectation)
                            verify_notices.assert_not_called()
                        self.assertEqual(any(args[0]=="ditto" for args in commands),success and copy_app)
                        self.assertEqual(commands[-1][:2],("hdiutil","detach"))


if __name__ == "__main__":
    unittest.main()
