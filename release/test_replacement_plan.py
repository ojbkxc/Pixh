"""Offline synthetic fixtures only: no repository, key, executable or network."""
import hashlib
import io
import json
import unittest
from unittest.mock import patch
import zipfile

import replacement_preflight as old
import replacement_plan as plan


def encode(value):
    return json.dumps(value, sort_keys=True).encode()


def fixture_backup(change=None):
    payload = ("object " + plan.OLD_COMMIT + "\ntype commit\ntag " + plan.TAG
               + "\ntagger Fixture <fixture@example.invalid> 0 +0000\n\nfixture\n").encode()
    tag_id = hashlib.sha1(b"tag " + str(len(payload)).encode() + b"\0" + payload).hexdigest()
    files = {f"Pixh-1.0.1-{target}.{ext}": f"fixture-{target}".encode()
             for target, ext in plan.TARGETS.items()}
    files["SHA256SUMS.txt"] = "".join(f"{plan.sha(raw)}  {name}\n"
                                    for name,raw in sorted(files.items())).encode()
    assets = {i: (name, len(raw), plan.sha(raw))
              for i,(name,raw) in enumerate(sorted(files.items()), 1)}
    manifest = {"repositoryId": plan.REPOSITORY_ID, "releaseId": plan.OLD_RELEASE,
                "tag": plan.TAG, "tagObject": tag_id, "sourceCommit": plan.OLD_COMMIT,
                "sourceTree": plan.OLD_TREE, "rawGitTagObjectPayloadPath": "metadata/tag-object.raw",
                "signatureStatus": "unsigned", "rawGitTagObjectVerified": True,
                "externalMutationPerformed": False, "checksumFileVerified": True,
                "assets": [{"id": i, "name": name, "bytes": n, "sha256": digest}
                           for i,(name,n,digest) in assets.items()]}
    release = {"id": plan.OLD_RELEASE, "tag_name": plan.TAG, "immutable": False,
               "draft": False, "prerelease": False,"name": "Fixture","body": "Fixture only",
               "target_commitish": "main",
               "assets": [{"id": i,"name": name,"size": n,"digest": "sha256:"+digest,"state":"uploaded"}
                          for i,(name,n,digest) in assets.items()]}
    members = {"BACKUP-MANIFEST.json": encode(manifest),
               **{"assets/"+name: raw for name,raw in files.items()},
               "metadata/repository.json": encode({"id":plan.REPOSITORY_ID,"full_name":"ojbkxc/Pixh"}),
               "metadata/release.json": encode(release),
               "metadata/commit.json": encode({"sha":plan.OLD_COMMIT,"commit":{"tree":{"sha":plan.OLD_TREE}}}),
               "metadata/tag-ref.json": encode({"ref":"refs/tags/"+plan.TAG,"object":{"sha":tag_id,"type":"tag"}}),
               "metadata/tag-object.json": encode({"sha":tag_id,"tag":plan.TAG,"object":{"sha":plan.OLD_COMMIT,"type":"commit"}}),
               "metadata/tag-object.raw": payload}
    original_manifest = plan.sha(members["BACKUP-MANIFEST.json"])
    if change:
        change(members)
    out = io.BytesIO()
    with zipfile.ZipFile(out,"w") as archive:
        for name,raw in members.items():
            archive.writestr(name,raw)
    raw = out.getvalue()
    return raw,assets,tag_id,original_manifest


class ReplacementPlanTests(unittest.TestCase):
    def backup(self, change=None):
        raw, assets, tag, digest = fixture_backup(change)
        with patch.multiple(plan, ASSETS=assets,OLD_TAG=tag,BACKUP_BYTES=len(raw),
                            BACKUP_MANIFEST=digest,BACKUP_ARCHIVE=plan.sha(raw)), \
             patch.object(old,"ASSETS",assets):
            return plan.verify_old_backup_bytes(raw)

    def test_backup_actual_bytes_and_raw_tag_verified(self):
        self.assertTrue(self.backup()["oldAssetBytesVerified"])
        self.assertTrue(self.backup()["rawAnnotatedTagVerified"])

    def test_backup_exact_inventory_manifest_and_content(self):
        changes = [
            lambda m: m.update({"unexpected.txt":b"x"}),
            lambda m: m.pop("metadata/tag-object.raw"),
            lambda m: m.update({"metadata/tag-object.raw":b"wrong"}),
            lambda m: m.update({"BACKUP-MANIFEST.json":b"{}"}),
            lambda m: m.update({"assets/SHA256SUMS.txt":b"wrong"}),
            lambda m: m.update({"metadata/release.json":b"{}"}),
            lambda m: m.update({"metadata/tag-ref.json":b"{}"}),
        ]
        for change in changes:
            with self.subTest(change=change),self.assertRaises(ValueError):
                self.backup(change)

    def signed(self):
        context = {"sourceCommit":"a"*40,"sourceTree":"b"*40,"runId":"12","runAttempt":"1","overlaySha256":"c"*64}
        keys = {"signer_sha256":"d"*64,"key_fingerprint":"e"*64,"verifier_sha256":"f"*64}
        handoffs = {t:"1"*64 for t in plan.TARGETS}
        rows=[]
        for t,e in plan.TARGETS.items():
            name=f"Pixh-1.0.1-{t}.{e}"
            rows.append({"target":t,"asset":name,"assetBytes":100,"assetSha256":"2"*64,
                         "signature":name+".sig","signatureBytes":300,"signatureSha256":"3"*64,
                         "handoffSha256":handoffs[t],"stageReceiptSha256":"4"*64,"signedReceiptSha256":"5"*64})
        signed={"schema":"pixh-private-signed-set-v1",**context,"version":"1.0.1",
                "signerSha256":keys["signer_sha256"],"publicKeyFingerprint":keys["key_fingerprint"],
                "verifierSha256":keys["verifier_sha256"],"targets":rows,"detachedSignaturesVerified":True,
                "trustedDigestOriginVerifiedHere":False,"osCodeSigningVerified":False,
                "automaticUpdaterVerified":False,"publicationAuthorized":False}
        raw=encode(signed)
        backup={"archiveSha256":plan.BACKUP_ARCHIVE,"manifestSha256":plan.BACKUP_MANIFEST,
                "archiveBytes":plan.BACKUP_BYTES,"oldAssetCount":5,"oldAssetBytesVerified":True,
                "rawAnnotatedTagVerified":True,"restorationMetadataVerified":True}
        return {"preflight":plan.old_preflight_expected(context["sourceCommit"]),"context":context,
                "signed_raw":raw,"verified_signed":signed,"trusted_signed_set_sha256":plan.sha(raw),
                "trusted_handoffs":handoffs,"backup":backup,**keys}

    def test_exact_nine_assets_and_manual_only_plan(self):
        value=plan._plan_from_verified(**self.signed())
        self.assertEqual(len(value["newAssets"]),9)
        self.assertEqual(len(value["checksumFileText"].splitlines()),8)
        self.assertEqual(plan.sha(value["checksumFileText"].encode()),value["newAssets"][-1]["sha256"])
        self.assertTrue(value["manualInstallSameVersionOnly"])
        self.assertFalse(value["publicationAuthorized"])
        self.assertTrue(value["requiresFreshRemoteRecheck"])
        self.assertNotIn("latest.json", [a["name"] for a in value["newAssets"]])

    def test_receipt_not_accepted_as_authority_or_wrong_digest(self):
        for key,change in [("trusted_signed_set_sha256","a"*64),
                           ("backup",{**self.signed()["backup"],"oldAssetBytesVerified":False}),
                           ("preflight",{**self.signed()["preflight"],"oldReleaseId":123}),
                           ("verified_signed",{**self.signed()["verified_signed"],"version":"1.0.2"})]:
            data=self.signed();data[key]=change
            with self.subTest(key=key),self.assertRaises(ValueError):
                plan._plan_from_verified(**data)

    def test_rehashed_wrong_signed_context_or_missing_target_still_fails(self):
        for mutate in [lambda s:s.update(runAttempt="2"),lambda s:s.update(publicationAuthorized=True),
                       lambda s:s.update(osCodeSigningVerified=True),lambda s:s["targets"].pop(),
                       lambda s:s["targets"][1].update(target=s["targets"][0]["target"]),
                       lambda s:s["targets"][0].update(signature="other.sig"),
                       lambda s:s["targets"][0].update(handoffSha256="0"*64)]:
            data=self.signed();mutate(data["verified_signed"])
            data["signed_raw"]=encode(data["verified_signed"])
            data["trusted_signed_set_sha256"]=plan.sha(data["signed_raw"])
            with self.subTest(mutate=mutate),self.assertRaises(ValueError):
                plan._plan_from_verified(**data)


if __name__ == "__main__":
    unittest.main()
