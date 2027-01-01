import copy
import io
import json
import os
import unittest
from unittest.mock import MagicMock, Mock, patch
from urllib.error import HTTPError, URLError

import replacement_preflight as gate

NEW = "a" * 40
REF = "refs/tags/" + gate.TAG
REMOTE = gate.OLD_TAG + "\t" + REF + "\n" + gate.OLD_COMMIT + "\t" + REF + "^{}"
ENV = dict(GITHUB_EVENT_NAME="workflow_dispatch", GITHUB_ACTIONS="true",
           RUNNER_ENVIRONMENT="github-hosted", GITHUB_REPOSITORY=gate.REPOSITORY,
           GITHUB_SHA=NEW, GH_TOKEN="synthetic-test-token")
ARGS = (NEW, gate.OLD_TAG, gate.OLD_COMMIT, str(gate.OLD_RELEASE),
        gate.BACKUP_MANIFEST, gate.BACKUP_ARCHIVE)


def fixtures():
    assets = [{"id": key, "name": v[0], "size": v[1], "digest": "sha256:" + v[2],
               "state": "uploaded"} for key, v in gate.ASSETS.items()]
    row = dict(id=gate.OLD_RELEASE, tag_name=gate.TAG, immutable=False, draft=False,
               prerelease=False, assets=assets)
    repo = dict(id=gate.REPOSITORY_ID, full_name=gate.REPOSITORY)
    return [repo, row, copy.deepcopy(row), copy.deepcopy(assets)]


class ReplacementTests(unittest.TestCase):
    def verify(self, *, args=ARGS, env=ENV, reads=None, remote=REMOTE):
        if reads is None:
            reads = fixtures()
        git_reads = [NEW, gate.OLD_TAG, gate.OLD_COMMIT, "tag", REMOTE, remote]
        with patch.dict(os.environ, env, clear=True), \
                patch.object(gate, "git", side_effect=git_reads), \
                patch.object(gate, "api_read", side_effect=reads) as api:
            result = gate.verify(*args)
            self.assertEqual(api.call_count, 4)
            return result

    def test_exact_match_not_backup_or_publication_proof(self):
        receipt = self.verify()
        self.assertEqual(receipt["oldAssetCount"], 5)
        self.assertIs(receipt["backupBytesVerifiedHere"], False)
        self.assertIs(receipt["signaturesVerifiedHere"], False)
        self.assertIs(receipt["publicationAuthorized"], False)

    def test_wrong_reservation_or_environment_fails_before_git_or_api(self):
        for i in range(len(ARGS)):
            args = list(ARGS)
            args[i] = gate.OLD_COMMIT if i == 0 else "wrong"
            with self.subTest(i=i), patch.dict(os.environ, ENV, clear=True), \
                    patch.object(gate, "git") as git, patch.object(gate, "api_read") as api:
                with self.assertRaises(ValueError):
                    gate.verify(*args)
                git.assert_not_called()
                api.assert_not_called()
        for bad in ({"GITHUB_SHA": gate.OLD_COMMIT}, {"GITHUB_EVENT_NAME":"push"},
                    {"GITHUB_REPOSITORY":"other/Pixh"}, {"RUNNER_ENVIRONMENT":"self-hosted"}):
            with self.subTest(bad=bad), patch.dict(os.environ, ENV | bad, clear=True), \
                    patch.object(gate, "git") as git, patch.object(gate, "api_read") as api:
                with self.assertRaises(ValueError):
                    gate.verify(*ARGS)
                git.assert_not_called()
                api.assert_not_called()

    def test_old_release_and_all_asset_fields_are_exact(self):
        for path, value in ((("id",), 1), (("tag_name",), "v1.0.2"),
                            (("immutable",), True), (("immutable",), None),
                            (("draft",), True), (("prerelease",), True),
                            (("assets", 0, "id"), 1),
                            (("assets", 0, "name"), "different"),
                            (("assets", 0, "size"), 1),
                            (("assets", 0, "digest"), None),
                            (("assets", 0, "state"), "new")):
            rows = fixtures()
            item = rows[1]
            for key in path[:-1]:
                item = item[key]
            item[path[-1]] = value
            with self.subTest(path=path), self.assertRaises(ValueError):
                self.verify(reads=rows)
        for i in (1, 2, 3):
            rows = fixtures()
            assets = rows[i]["assets"] if i < 3 else rows[i]
            assets.append(copy.deepcopy(assets[0]))
            with self.subTest(i=i), self.assertRaises(ValueError):
                self.verify(reads=rows)
        for i in (1, 2, 3):
            rows = fixtures()
            assets = rows[i]["assets"] if i < 3 else rows[i]
            assets.pop()
            with self.subTest(i=i), self.assertRaises(ValueError):
                self.verify(reads=rows)
        rows = fixtures()
        rows[0]["id"] += 1
        with self.assertRaises(ValueError):
            self.verify(reads=rows)

    def test_old_tag_changed_after_api_fails(self):
        with self.assertRaises(ValueError):
            self.verify(remote=NEW + "\t" + REF + "\n" + gate.OLD_COMMIT + "\t" + REF + "^{}")
        for i, bad in ((0, gate.OLD_COMMIT), (1, NEW), (2, NEW),
                       (3, "commit"), (4, gate.OLD_TAG + "\t" + REF)):
            vals = [NEW, gate.OLD_TAG, gate.OLD_COMMIT, "tag", REMOTE, REMOTE]
            vals[i] = bad
            with self.subTest(i=i), patch.dict(os.environ, ENV, clear=True), \
                    patch.object(gate, "git", side_effect=vals), \
                    patch.object(gate, "api_read") as api:
                with self.assertRaises(ValueError):
                    gate.verify(*ARGS)
                api.assert_not_called()

    def test_api_read_official_get_only_bounded_fail_closed(self):
        for code in (301, 401, 403, 404, 429, 500):
            opener = Mock()
            opener.open.side_effect = HTTPError("https://api.github.com", code, "", {}, io.BytesIO())
            with self.subTest(code=code), self.assertRaises(ValueError):
                gate.api_read("/releases/505612377", "synthetic", opener)
        opener = Mock()
        opener.open.side_effect = URLError("test")
        with self.assertRaises(ValueError):
            gate.api_read("", "synthetic", opener)
        opener.open.side_effect = None
        response = MagicMock()
        opener.open.return_value = MagicMock()
        opener.open.return_value.__enter__.return_value = response
        response.status = 200
        response.headers = {}
        response.read.return_value = json.dumps(fixtures()[0]).encode()
        self.assertEqual(gate.api_read("", "synthetic", opener), fixtures()[0])
        req = opener.open.call_args.args[0]
        self.assertEqual(req.host, "api.github.com")
        self.assertEqual(req.get_method(), "GET")
        self.assertEqual(response.read.call_args.args, (gate.LIMIT + 1,))
        response.headers = {"Link":"next"}
        with self.assertRaises(ValueError):
            gate.api_read("", "synthetic", opener)
        response.headers = {}
        response.read.return_value = b"x" * (gate.LIMIT + 1)
        with self.assertRaises(ValueError):
            gate.api_read("", "synthetic", opener)


if __name__ == "__main__":
    unittest.main()
