import copy
import hashlib
import http.client
import contextlib
import io
import os
import json
from pathlib import Path
import tempfile
import unittest
import urllib.error
from unittest.mock import patch

from repo_identity import REPOSITORY_ID
from private_job_context import (main, lookup_context, pair_after_system_install,
                                 JobContextRefusal, REPOSITORY, API, WORKFLOW)
from staging_preflight import NORMAL

SOURCE = "a" * 40
TREE = "b" * 40
RUN = "123"
ATTEMPT = "2"
JOB = "456"
TARGET = "linux-x64"
NOTICE = "d" * 64
IDENTITY = json.loads((Path(__file__).parent / "identity.json").read_text())
ENV = {"GITHUB_ACTIONS":"true", "CI":"true", "RUNNER_ENVIRONMENT":"github-hosted",
       "GITHUB_REPOSITORY":REPOSITORY, "GITHUB_JOB":"native", "GITHUB_WORKFLOW":WORKFLOW,
       "GITHUB_REF":"refs/heads/release-candidate/private", "GITHUB_SHA":SOURCE,
       "GITHUB_RUN_ID":RUN, "GITHUB_RUN_ATTEMPT":ATTEMPT,
       "PIXH_TARGET_PLATFORM":TARGET, "RUNNER_NAME":"GitHub Actions 7"}
ROOT = f"/repos/{REPOSITORY}/actions/runs/{RUN}/attempts/{ATTEMPT}"


class JobContextTests(unittest.TestCase):
    def responses(self):
        run = {"id":int(RUN), "run_attempt":int(ATTEMPT), "head_sha":SOURCE,
               "head_branch":"release-candidate/private", "name":WORKFLOW,
               "status":"in_progress", "path":".github/workflows/native.yml@release-candidate/private",
               "repository":{"full_name":REPOSITORY, "id":REPOSITORY_ID},
               "head_commit":{"id":SOURCE, "tree_id":TREE}}
        job = {"id":int(JOB), "run_id":int(RUN), "head_sha":SOURCE,
               "name":f"Desktop compilation ({TARGET})", "status":"in_progress",
               "conclusion":None, "runner_name":ENV["RUNNER_NAME"],
               "url":f"{API}/repos/{REPOSITORY}/actions/jobs/{JOB}"}
        return {ROOT:run, ROOT+"/jobs?per_page=100":{"total_count":1,"jobs":[job]}}

    def test_authoritative_numeric_job_not_workflow_job_slug(self):
        responses = self.responses()
        observed = lookup_context(ENV, responses.__getitem__)
        self.assertEqual(observed, {"sourceCommit":SOURCE,"sourceTree":TREE,
                         "runId":RUN,"runAttempt":ATTEMPT,"jobId":JOB,"target":TARGET})
        self.assertNotEqual(observed["jobId"], ENV["GITHUB_JOB"])

    def test_queued_matrix_aggregate_accepts_only_exact_running_leaf(self):
        # Actual GitHub run 52953752511 remained queued while two native
        # matrix jobs were in_progress. Never accept a queued target leaf.
        data = self.responses()
        data[ROOT]["status"] = "queued"
        jobs = data[ROOT+"/jobs?per_page=100"]
        sibling = dict(jobs["jobs"][0], id=999, name="Desktop compilation (macos-x64)",
                       status="queued",runner_name=None)
        jobs["jobs"].append(sibling)
        jobs["total_count"] = 2
        self.assertEqual(lookup_context(ENV, data.__getitem__)["jobId"], JOB)
        jobs["jobs"][0]["status"] = "queued"
        with self.assertRaisesRegex(ValueError,"job-context-job-status"):
            lookup_context(ENV, data.__getitem__)
        jobs["jobs"][0]["status"] = "in_progress"
        jobs["jobs"][0]["runner_name"] = "other runner"
        with self.assertRaisesRegex(ValueError,"job-context-job-runner"):
            lookup_context(ENV, data.__getitem__)

    def test_unavailable_diagnostics_never_echo_arbitrary_errors(self):
        sentinel = "SYNTHETIC-DO-NOT-LOG"
        errors = [
            (JobContextRefusal("job-context-run-status"), "job-context-run-status"),
            (JobContextRefusal(sentinel), "job-context-validation"),
            (ValueError(sentinel), "job-context-invalid-response"),
            (json.JSONDecodeError(sentinel,sentinel,0), "job-context-invalid-json"),
            (urllib.error.HTTPError("https://example.invalid/"+sentinel,403,sentinel,{},None),
             "job-context-http-403"),
            (http.client.IncompleteRead(sentinel.encode()), "job-context-transport"),
            (RuntimeError(sentinel), "job-context-unexpected"),
        ]
        for error, reason in errors:
            with self.subTest(reason=reason), \
                 patch.dict(os.environ, {"PIXH_JOB_LOOKUP_TOKEN":sentinel},clear=True), \
                 patch("private_job_context.lookup_context",side_effect=error), \
                 patch("builtins.open") as output, contextlib.redirect_stdout(io.StringIO()) as log:
                main()
            output.assert_not_called()
            self.assertIn("reason="+reason+";",log.getvalue())
            self.assertNotIn(sentinel,log.getvalue())
            self.assertNotIn("https://",log.getvalue())

    def test_case_only_rename_keeps_exact_repository_identity(self):
        data = self.responses()
        data[ROOT]["repository"]["full_name"] = "ojbkxc/PIXH"
        data[ROOT+"/jobs?per_page=100"]["jobs"][0]["url"] = f"{API}/repos/ojbkxc/PIXH/actions/jobs/{JOB}"
        old_env = dict(ENV, GITHUB_REPOSITORY="ojbkxc/PIXH")
        self.assertEqual(lookup_context(old_env, data.__getitem__)["jobId"], JOB)
        data[ROOT]["repository"]["id"] = REPOSITORY_ID + 1
        with self.assertRaises(ValueError):
            lookup_context(old_env, data.__getitem__)

    def test_wrong_run_or_workflow_or_tree_rejected(self):
        for key, bad in (("id",124), ("run_attempt",1), ("head_sha","c"*40),
                         ("head_branch","main"), ("name","other"),
                         ("path",".github/workflows/other.yml"), ("status","completed"),
                         ("repository",{"full_name":"bad/repo"}), ("head_commit",{"id":SOURCE})):
            with self.subTest(key=key):
                data = self.responses()
                data[ROOT][key] = bad
                with self.assertRaises(ValueError):
                    lookup_context(ENV,data.__getitem__)

    def test_wrong_target_runner_or_ambiguous_job_rejected(self):
        for key, bad in (("id","456"), ("run_id",124), ("head_sha","c"*40),
                         ("runner_name","different runner"), ("status","completed"),
                         ("name","Desktop compilation (windows-x64)"), ("conclusion","success"),
                         ("url","https://example.invalid/jobs/456"), ("run_attempt",1)):
            with self.subTest(key=key):
                data = self.responses()
                data[ROOT+"/jobs?per_page=100"]["jobs"][0][key] = bad
                with self.assertRaises(ValueError):
                    lookup_context(ENV,data.__getitem__)
        for truncated in (True,False):
            data = self.responses()
            jobs = data[ROOT+"/jobs?per_page=100"]
            jobs["total_count"] = 2
            if not truncated:
                jobs["jobs"].append(copy.deepcopy(jobs["jobs"][0]))
            with self.assertRaises(ValueError):
                lookup_context(ENV,data.__getitem__)

    def test_truncated_https_response_yields_no_job_identity(self):
        with patch.dict(os.environ, {"PIXH_JOB_LOOKUP_TOKEN": "synthetic"}, clear=True), \
             patch("private_job_context.lookup_context", side_effect=http.client.IncompleteRead(b"")), \
             patch("builtins.open") as output, contextlib.redirect_stdout(io.StringIO()) as log:
            main()
        output.assert_not_called()
        self.assertIn("identity unavailable", log.getvalue())

    def test_non_rc_and_non_hosted_no_lookup(self):
        for key, bad in (("GITHUB_REF","refs/heads/main"), ("RUNNER_ENVIRONMENT","self-hosted"),
                         ("GITHUB_JOB","other"), ("GITHUB_SHA","not-a-sha")):
            changed = dict(ENV, **{key:bad})
            with self.subTest(key=key), self.assertRaises(ValueError):
                lookup_context(changed,lambda _:self.fail("unexpected lookup"))


class PairIntegrationTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve(strict=True)
        version = IDENTITY["version"]
        asset = f"Pixh-{version}-{TARGET}.deb"
        self.path = self.root / asset
        self.path.write_bytes(b"synthetic candidate after system install")
        digest = hashlib.sha256(self.path.read_bytes()).hexdigest()
        normal = {**dict.fromkeys(NORMAL, True),
                  "scope":"private-extracted-normal-executable",
                  "systemInstallationPerformed":False}
        self.candidate = {"status":"verified-unsigned-candidate-byte-inspection",
            "sourceTree":TREE, "runId":RUN, "runAttempt":ATTEMPT, "nativeSha256":"e"*64,
            "candidate":{"schemaVersion":1,"version":version,"tag":"v"+version,
                         "sourceCommit":SOURCE,"target":TARGET,"asset":asset,
                         "bytes":self.path.stat().st_size,"sha256":digest}, **normal,
            "functionalSmokeScope":"separate-feature-workflow-gate","signatureStatus":"not-verified",
            "actualSystemInstallation":False,"publication":"disabled",
            "noticeResources":{"scope":"actual-package-notice-resource-subset-not-linked-runtime-graph",
                "inventorySha256":NOTICE,"projectLicenseVerified":True,"licenseComplianceVerified":False}}
        self.installed = {"status":"disposable-runner-system-install-and-remove-verified",
            "scope":"native-package-install","sourceCommit":SOURCE,"target":TARGET,
            "assetSha256":digest,"noticeInventorySha256":NOTICE,
            "normalLaunch":dict(normal,scope="system-installed-normal-executable"),
            "systemInstallationPerformed":True,"signatureStatus":"not-verified",
            "uninstallScope":"owned-package-or-app-removed","licenseComplianceVerified":False,
            "gatekeeperOrSmartScreenVerified":False,"publication":"disabled"}
        self.context = {"sourceCommit":SOURCE,"sourceTree":TREE,"runId":RUN,
                        "runAttempt":ATTEMPT,"jobId":JOB,"target":TARGET}

    def pair(self, context_raw):
        return pair_after_system_install(IDENTITY,self.candidate,self.installed,self.path,
                 source=SOURCE,tree=TREE,run_id=RUN,attempt=ATTEMPT,target=TARGET,
                 notice_inventory=NOTICE,context_raw=context_raw)

    def test_missing_lookup_no_fabricated_pair(self):
        with patch("staging_install_preflight.bind_installed_candidate") as binder:
            result = self.pair("")
            binder.assert_not_called()
        self.assertEqual(result["status"],"same-job-private-install-pair-unavailable")
        self.assertNotIn("binding",result)
        self.assertFalse(result["stagingAuthorized"])

    def test_actual_pair_invocation_requires_post_install_exact_bytes(self):
        result = self.pair(json.dumps(self.context))
        self.assertEqual(result["status"],"same-job-private-install-pair-bound-not-authenticated")
        self.assertEqual(result["binding"]["jobId"],JOB)
        self.assertFalse(result["stagingAuthorized"])
        self.path.write_bytes(b"mutated")
        with self.assertRaises(ValueError):
            self.pair(json.dumps(self.context))

    def test_api_context_cross_tree_and_bad_job_fail_closed(self):
        for key,value in (("sourceTree","c"*40),("runId","124"),("jobId","native"),
                          ("target","windows-x64")):
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.pair(json.dumps(dict(self.context,**{key:value})))


if __name__ == "__main__":
    unittest.main()
