"""Offline negative and custody checks for the public install gate.

The only paths are temporary synthetic local fixtures. The real system
installer core is mocked and must never be reached on a refusal.
"""
from contextlib import redirect_stdout
import errno
import io
import json
import os
from pathlib import Path
import plistlib
import sqlite3
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock

import private_candidate as candidate
import public_release_audit_context as job
import public_release_audit_install as audit


AUDIT_SHA = "a" * 40
AUDIT_TREE = "b" * 40


def fake_env():
    return {
        "GITHUB_ACTIONS": "true", "CI": "true", "RUNNER_ENVIRONMENT": "github-hosted",
        "GITHUB_REPOSITORY": "ojbkxc/Pixh", "GITHUB_REPOSITORY_ID": "1519224815",
        "GITHUB_EVENT_NAME": "workflow_dispatch", "GITHUB_JOB": "audit",
        "GITHUB_WORKFLOW": job.WORKFLOW, "GITHUB_SHA": AUDIT_SHA,
        "GITHUB_WORKFLOW_SHA": AUDIT_SHA, "GITHUB_REF": "refs/heads/main",
        "GITHUB_WORKFLOW_REF": "ojbkxc/Pixh/" + job.WORKFLOW_PATH + "@refs/heads/main",
        "GITHUB_RUN_ID": "456789", "GITHUB_RUN_ATTEMPT": "1", "RUNNER_NAME": "synthetic-runner",
        "PIXH_PUBLIC_AUDIT_INTENT": job.INTENT, "PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL": "1",
        "PIXH_TARGET_PLATFORM": "linux-x64", "PIXH_PUBLIC_AUDIT_EXPECTED_WORKFLOW_SHA": AUDIT_SHA,
        "RUNNER_OS": "Linux", "RUNNER_ARCH": "X64",
    }


def fake_context():
    return {"auditCommit": AUDIT_SHA, "auditTree": AUDIT_TREE, "runId": "456789",
            "runAttempt": "1", "jobId": "123456", "target": "linux-x64",
            "workflowPath": job.WORKFLOW_PATH}


def api_fixture():
    run = {"id": 456789, "run_attempt": 1, "head_sha": AUDIT_SHA,
           "head_branch": "main", "event": "workflow_dispatch", "name": job.WORKFLOW,
           "path": job.WORKFLOW_PATH, "status": "in_progress",
           "repository": {"id": 1519224815, "full_name": "ojbkxc/Pixh"},
           "head_commit": {"id": AUDIT_SHA, "tree_id": AUDIT_TREE}}
    leaf = {"id": 123456, "run_id": 456789, "run_attempt": 1, "head_sha": AUDIT_SHA,
            "name": "Audit public installer (linux-x64)", "status": "in_progress",
            "conclusion": None, "runner_name": "synthetic-runner",
            "url": "https://api.github.com/repos/ojbkxc/Pixh/actions/jobs/123456"}
    return run, leaf


class JobContextTests(unittest.TestCase):
    def test_actual_audit_commit_and_current_leaf_selected(self):
        run, leaf = api_fixture()
        def get_json(path):
            return {"total_count": 1, "jobs": [leaf]} if path.endswith("/jobs?per_page=100") else run
        self.assertEqual(job.resolve_context(fake_env(), get_json), fake_context())

    def test_non_hosted_nonmanual_wrong_commit_and_no_opt_in_refused_before_lookup(self):
        for key,value in (
            ("RUNNER_ENVIRONMENT","self-hosted"), ("CI","false"),
            ("GITHUB_EVENT_NAME","push"), ("PIXH_ALLOW_DISPOSABLE_SYSTEM_INSTALL","0"),
            ("PIXH_PUBLIC_AUDIT_INTENT","release"), ("GITHUB_REPOSITORY_ID","1519224816"),
            ("GITHUB_WORKFLOW_SHA",audit.SOURCE),
            ("PIXH_PUBLIC_AUDIT_EXPECTED_WORKFLOW_SHA",audit.SOURCE),
            ("GITHUB_WORKFLOW_REF","ojbkxc/Pixh/.github/workflows/release.yml@refs/heads/main"),
        ):
            env = fake_env()
            env[key] = value
            reader = mock.Mock()
            with self.subTest(key=key), self.assertRaises(job.PublicAuditContextError):
                job.resolve_context(env,reader)
            reader.assert_not_called()

    def test_audit_context_never_accepts_original_release_or_wrong_leaf(self):
        run, leaf = api_fixture()
        for change in ({"status":"queued"}, {"run_id":52998920799}, {"head_sha":audit.SOURCE},
                       {"runner_name":"other"}, {"name":"Audit public installer (windows-x64)"}):
            other = dict(leaf, **change)
            def get_json(path):
                return {"total_count":1,"jobs":[other]} if path.endswith("/jobs?per_page=100") else run
            with self.subTest(change=change), self.assertRaises(job.PublicAuditContextError):
                job.resolve_context(fake_env(),get_json)
        env = fake_env()
        bad = dict(fake_context(),auditCommit=audit.SOURCE)
        env[job.CONTEXT_ENV] = json.dumps(bad)
        with self.assertRaises(job.PublicAuditContextError):
            job.read_context(env,"linux-x64")


class InstallGuardTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name).resolve()
        self.workspace = self.root/"workspace"
        self.temp = self.root/"runner-temp"
        self.harness = self.workspace/"audit-harness"
        self.source = self.workspace/"published-source"
        self.work = self.temp/"work"
        for path in (self.harness,self.source,self.work):
            path.mkdir(parents=True)
        self.env = fake_env()
        self.env.update(GITHUB_WORKSPACE=str(self.workspace), RUNNER_TEMP=str(self.temp))
        self.env[job.CONTEXT_ENV]=json.dumps(fake_context())
        (self.source/"release").mkdir()
        (self.source/"release/identity.json").write_text(json.dumps({
            "schemaVersion":1,"version":"1.0.1","product":"Pixh","repository":"ojbkxc/Pixh",
            "appIdentifier":"com.ojbkxc.pixh","executable":"pixh",
            "publication":{"state":"disabled","updateEndpoint":None,
                           "updaterPublicKey":None,"signingEnabled":False},
        }),encoding="utf-8")
        self.system = mock.patch.object(audit.host_platform,"system",return_value="Linux")
        self.machine = mock.patch.object(audit.host_platform,"machine",return_value="x86_64")
        self.system.start(); self.machine.start()
        self.addCleanup(self.system.stop); self.addCleanup(self.machine.stop)
        self.git = mock.patch.object(audit,"git_text",side_effect=self.git_value)
        self.git.start()
        self.addCleanup(self.git.stop)

    def git_value(self,root,*args):
        if args == ("rev-parse","HEAD"):
            return AUDIT_SHA if root == self.harness else audit.SOURCE
        if args == ("rev-parse","HEAD^{tree}"):
            return AUDIT_TREE if root == self.harness else audit.TREE
        if args == ("status","--porcelain","--untracked-files=no"):
            return ""
        if args[:2] == ("rev-parse","--verify"):
            return audit.SOURCE_HELPERS[args[2].removeprefix("HEAD:")]
        raise AssertionError("unknown fixture git request")

    def test_source_and_audit_workflow_provenance_remain_distinct(self):
        context, identity = audit.guard_sources(self.source,"linux-x64",self.env,harness=self.harness)
        self.assertEqual(context,fake_context())
        self.assertEqual(identity["version"],"1.0.1")
        real = self.git_value
        def wrong_source(root,*args):
            if root == self.source and args == ("rev-parse","HEAD"):
                return AUDIT_SHA
            return real(root,*args)
        with mock.patch.object(audit,"git_text",side_effect=wrong_source):
            with self.assertRaisesRegex(ValueError,"public-audit-published-source"):
                audit.guard_sources(self.source,"linux-x64",self.env,harness=self.harness)
        with self.assertRaisesRegex(ValueError,"public-audit-distinct-checkouts"):
            audit.guard_sources(self.harness,"linux-x64",self.env,harness=self.harness)

    def test_temp_directory_scope_and_no_inherited_token(self):
        self.assertEqual(audit.guard_work(self.work,self.env,empty=True),self.work)
        for wrong in (self.temp,self.source,self.workspace,self.root):
            with self.subTest(path=wrong.name), self.assertRaises(ValueError):
                audit.guard_work(wrong,self.env,empty=True)
        (self.work/"prior").write_bytes(b"synthetic")
        with self.assertRaisesRegex(ValueError,"not-empty"):
            audit.guard_work(self.work,self.env,empty=True)
        for name in (job.TOKEN_ENV,"ACTIONS_RUNTIME_TOKEN","ACTIONS_ID_TOKEN_REQUEST_TOKEN"):
            with self.subTest(credential=name):
                self.env[name]="SYNTHETIC-DO-NOT-LOG"
                with self.assertRaisesRegex(ValueError,"unexpected-credential"):
                    audit.guard_sources(self.source,"linux-x64",self.env,harness=self.harness)
                del self.env[name]

    def fake_verified(self):
        from public_release_audit_fetch import MANIFEST
        manifest=json.loads(MANIFEST.read_text(encoding="utf-8"))
        asset=manifest["assets"]["linux-x64"]
        path=self.work/asset["name"]
        path.write_bytes(b"not-the-public-installer")
        return SimpleNamespace(path=path,manifest=manifest,target="linux-x64",asset=asset)

    def test_real_synthetic_asset_wrong_bytes_refused_no_installer(self):
        verified=self.fake_verified()
        with mock.patch.object(audit,"_install_after_verified_guard") as install:
            with self.assertRaisesRegex(ValueError,"public-audit-asset-digest"):
                audit.guard_asset(verified,"linux-x64",self.work)
            install.assert_not_called()

    def test_pin_mismatch_and_cross_target_refused_before_digest(self):
        verified=self.fake_verified()
        with mock.patch.object(audit,"file_digest") as digest:
            verified.manifest["sourceCommit"]=AUDIT_SHA
            with self.assertRaisesRegex(ValueError,"manifest-binding"):
                audit.guard_asset(verified,"linux-x64",self.work)
            verified.manifest["sourceCommit"]=audit.SOURCE
            verified.asset["sha256"]="e"*64
            with self.assertRaisesRegex(ValueError,"pinned-asset"):
                audit.guard_asset(verified,"linux-x64",self.work)
            with self.assertRaisesRegex(ValueError,"asset-target"):
                audit.guard_asset(verified,"windows-x64",self.work)
            digest.assert_not_called()

    def test_forged_checksum_or_original_receipt_refused_before_digest(self):
        for change in ("checksum","original-receipt"):
            with self.subTest(change=change):
                verified=self.fake_verified()
                if change == "checksum":
                    verified.manifest["checksum"]["sha256"]="e"*64
                else:
                    verified.asset["originalCandidateReceiptSha256"]="e"*64
                with mock.patch.object(audit,"file_digest") as digest:
                    with self.assertRaisesRegex(ValueError,"full-manifest-binding"):
                        audit.guard_asset(verified,"linux-x64",self.work)
                    digest.assert_not_called()

    def test_missing_actual_normal_proof_refuses_install_core(self):
        verified=self.fake_verified()
        meta=(1,2,3)
        with mock.patch.object(audit,"guard_asset",return_value=(verified.path,meta)), \
                mock.patch.object(audit,"_install_after_verified_guard") as install:
            with self.assertRaisesRegex(ValueError,"extracted-normal-proof"):
                audit.exact_public_install(verified,self.source,"linux-x64",self.work,self.env,
                    {},self.work/"pixh",(1,"a"*64),SimpleNamespace(inventory_sha256=audit.NOTICE),meta,
                    harness=self.harness)
            install.assert_not_called()



class DiagnosticBoundaryTests(unittest.TestCase):
    def capture_refusal(self, stage, action, error, expected, *, cleanup=None):
        out = io.StringIO()
        with redirect_stdout(out), self.assertRaises(type(error)) as raised:
            with audit.audit_failure_boundary(stage):
                action()
        self.assertIs(raised.exception, error)
        wanted = "PIXH_PUBLIC_AUDIT_FAILURE_" + expected + "\n"
        if cleanup is not None:
            wanted += "PIXH_PUBLIC_AUDIT_CLEANUP_" + cleanup + "\n"
        self.assertEqual(out.getvalue(), wanted)

    def test_asset_changed_vs_unknown_exact_error_no_raw_data(self):
        for error, expected in (
                (ValueError("public-audit-asset-changed"), "PUBLIC_AUDIT_ASSET_CHANGED"),
                (ValueError("public-audit-asset-changed SECRET/path"), "UNCLASSIFIED"),
                (ValueError("SECRET", "public-audit-asset-changed"), "UNCLASSIFIED")):
            with self.subTest(expected=expected):
                self.capture_refusal("ASSET_CHECK", mock.Mock(side_effect=error), error,
                                     "ASSET_CHECK_" + expected)

    def test_normal_helper_cleanup_phase_and_windows_error_without_paths(self):
        for code, expected in ((2, "WIN_FILE_NOT_FOUND"), (3, "WIN_PATH_NOT_FOUND"),
                               (5, "WIN_ACCESS_DENIED"), (32, "WIN_SHARING_VIOLATION"),
                               (145, "WIN_DIR_NOT_EMPTY"), (999, "OS_ERROR")):
            with self.subTest(code=code):
                error = OSError("SECRET OS ERROR and path")
                error.winerror = code
                with mock.patch.object(audit.normal_launch,"cleanup_identity",side_effect=error):
                    self.capture_refusal("EXTRACTED_NORMAL",
                        lambda: audit.normal_launch.remove_owned_profile(
                            Path("never-touched"), "windows-x64", (1, 2, 3)),
                        error, "NORMAL_PROFILE_CLEANUP_" + expected,
                        cleanup="NO_CALLBACK" if code == 2 else None)

    def test_exact_callback_operation_path_and_missing_proof_categories(self):
        # Synthetic callback only: no real directory or installer is used.
        root = (Path.cwd() / "SECRET-OWNER").absolute()
        token = "12345678-aaaa-bbbb-cccc-123456789abc"
        known = root / "EBWebView/Default/Network" / (token + ".tmp")
        other = root / "EBWebView/Default/Network" / ("SECRET" + token + ".tmp")
        cases = (
            (os.unlink, other, False, "UNLINK_PATH_REJECTED_NETWORK_DIRECT_OTHER_PREFIX_UUID_TMP"),
            (os.unlink, known, False, "UNLINK_MISSING_PROOF_REJECTED_NETWORK_DIRECT_UUID_TMP"),
            (os.rmdir, known, False, "RMDIR_NOT_UNLINK_NETWORK_DIRECT_UUID_TMP"),
            (os.scandir, root, False, "SCANDIR_NOT_UNLINK_ROOT"),
        )
        for func, path, accepted, expected in cases:
            with self.subTest(expected=expected):
                error = FileNotFoundError(errno.ENOENT, "SECRET", str(path))
                error.winerror = 2
                def fake_rmtree(_root, *, onerror):
                    onerror(func, str(path), (type(error), error, None))
                with mock.patch.object(audit.normal_launch.shutil, "rmtree", side_effect=fake_rmtree), \
                        mock.patch.object(audit.normal_launch, "cleanup_identity", return_value=(1,2,3)), \
                        mock.patch.object(audit.normal_launch, "_missing_owned_leaf",
                                          return_value=((4,5),) if accepted else None):
                    self.capture_refusal("EXTRACTED_NORMAL",
                        lambda: audit.normal_launch.remove_owned_profile(root, "windows-x64", (1,2,3)),
                        error, "NORMAL_PROFILE_CLEANUP_WIN_FILE_NOT_FOUND", cleanup=expected)

    def test_accepted_callback_retry_retains_pending_proof_no_raw_path(self):
        root = (Path.cwd() / "SECRET-OWNER").absolute()
        path = root / "EBWebView/Default/Network/12345678-aaaa-bbbb-cccc-123456789abc.tmp"
        error = FileNotFoundError(errno.ENOENT, "SECRET", str(path))
        error.winerror = 2
        def fake_rmtree(_root, *, onerror):
            onerror(os.unlink, str(path), (type(error), error, None))
        with mock.patch.object(audit.normal_launch.shutil,"rmtree",side_effect=fake_rmtree), \
                mock.patch.object(audit.normal_launch,"cleanup_identity",return_value=(1,2,3)), \
                mock.patch.object(audit.normal_launch,"_missing_owned_leaf",return_value=((4,5),)), \
                mock.patch.object(audit.normal_launch.time,"monotonic",side_effect=[0,6]):
            self.capture_refusal("EXTRACTED_NORMAL",
                lambda: audit.normal_launch.remove_owned_profile(root,"windows-x64",(1,2,3)),
                error,"NORMAL_PROFILE_CLEANUP_WIN_FILE_NOT_FOUND",
                cleanup="UNLINK_ACCEPTED_RETRY_PENDING_NETWORK_DIRECT_UUID_TMP")

    def test_lexical_categories_never_contain_raw_path(self):
        root = (Path.cwd() / "SECRET-OWNER").absolute()
        leaf = root / "EBWebView/Default/Cache/no_vary_search/snapshot-new.baf"
        self.assertEqual(audit.cleanup_path_category(root, leaf, leaf),
                         "CACHE_NESTED_SNAPSHOT_NEW_BAF")
        self.assertEqual(audit.cleanup_path_category(root, leaf, root),
                         "FILENAME_MISMATCH")
        self.assertEqual(audit.cleanup_path_category(root, root.parent, root.parent),
                         "OUTSIDE_ROOT")
        self.assertEqual(audit.cleanup_path_category(root, Path("SECRET"), Path("SECRET")),
                         "NOT_ABSOLUTE")
        self.assertEqual(audit.cleanup_path_category(root, None, None),
                         "PATH_UNAVAILABLE")

    def test_launch_subprocess_class_without_arguments_or_stderr(self):
        for error, expected in (
                (subprocess.CalledProcessError(17, ["SECRET"], stderr=b"SECRET"), "SUBPROCESS_FAILED"),
                (subprocess.TimeoutExpired(["SECRET"], 2, stderr=b"SECRET"), "SUBPROCESS_TIMEOUT")):
            with self.subTest(expected=expected):
                with mock.patch.object(audit.normal_launch.subprocess,"Popen",side_effect=error):
                    self.capture_refusal("EXTRACTED_NORMAL",
                        lambda: audit.normal_launch.launch_once(
                            Path("never-touched"), "windows-x64", Path("."), {}, "Pixh"),
                        error, "NORMAL_LAUNCH_EXIT_" + expected)

    def test_unclassified_sqlite_is_fixed_and_success_is_silent(self):
        error = sqlite3.OperationalError("SECRET database path")
        self.capture_refusal("EXTRACTED_NORMAL", mock.Mock(side_effect=error), error,
                             "EXTRACTED_NORMAL_SQLITE_FAILED")
        out = io.StringIO()
        with redirect_stdout(out):
            with audit.audit_failure_boundary("ASSET_CHECK"):
                pass
            with audit.audit_failure_boundary("EXTRACTED_NORMAL"):
                pass
        self.assertEqual(out.getvalue(), "")


class DmgBoundaryTests(unittest.TestCase):
    def test_public_hash_only_does_not_relax_normal_build_tuple(self):
        with mock.patch.object(candidate,"command") as run:
            for size_hash, public_hash in ((None,None), ((1,"a"*64),"a"*64), (None,"invalid")):
                with self.subTest(public_hash=public_hash), self.assertRaises(ValueError):
                    candidate.inspect_dmg(Path("fake"),Path("fake"),{}, "macos-arm64",
                                          size_hash,published_native_sha=public_hash)
            run.assert_not_called()

    def test_public_sha_checked_in_same_readonly_mount_fixture(self):
        import hashlib
        import shutil
        with tempfile.TemporaryDirectory() as temp:
            work=Path(temp).resolve()
            artifact=work/"fake.dmg"
            artifact.write_bytes(b"synthetic-not-a-real-dmg")
            ident={"appIdentifier":"com.ojbkxc.pixh","version":"1.0.1"}
            payload=b"synthetic native payload"
            expected=hashlib.sha256(payload).hexdigest()
            def fake_command(*args,**kwargs):
                if args[:2]==("hdiutil","attach"):
                    mount=Path(args[args.index("-mountpoint")+1])
                    contents=mount/"Pixh.app/Contents"
                    (contents/"MacOS").mkdir(parents=True)
                    (contents/"MacOS/pixh").write_bytes(payload)
                    (contents/"Info.plist").write_bytes(plistlib.dumps({
                        "CFBundleIdentifier":"com.ojbkxc.pixh",
                        "CFBundleShortVersionString":"1.0.1","CFBundleExecutable":"pixh"}))
                    return b""
                if args[:2]==("hdiutil","detach"):
                    return b""
                if args[0]=="ditto":
                    shutil.copytree(args[1],args[2])
                    return b""
                raise AssertionError("unexpected fixture command")
            with mock.patch.object(candidate,"command",side_effect=fake_command), \
                    mock.patch.object(candidate,"assert_arch"):
                result=candidate.inspect_dmg(artifact,work,ident,"macos-arm64",None,True,
                                             published_native_sha=expected)
            self.assertEqual(candidate.file_digest(result),(len(payload),expected))


if __name__ == "__main__":
    unittest.main()
