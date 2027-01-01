"""Fully synthetic API and archive fixtures; no real token/network/crypto."""
import hashlib
import json
from pathlib import Path
import stat
import tempfile
import unittest
import zipfile
from unittest.mock import patch
import io
import os

import actions_ciphertext_intake as gate

CTX = {"sourceCommit":"a"*40,"sourceTree":"b"*40,"runId":"123","runAttempt":"1","overlaySha256":"c"*64}
PINS = {t:"d"*64 for t in gate.TARGETS}
RECIPIENT="e"*64


def digest(b):
    return hashlib.sha256(b).hexdigest()


def zip_bytes(name, body, *, mode=stat.S_IFREG|0o600, extra=None, compression=zipfile.ZIP_STORED):
    buf=io.BytesIO()
    with zipfile.ZipFile(buf,"w",compression=compression) as z:
        i=zipfile.ZipInfo(name)
        i.create_system=3;i.external_attr=mode<<16;i.compress_type=compression
        z.writestr(i,body)
        if extra:
            z.writestr(extra,b"unknown")
    return buf.getvalue()


class FakeApi:
    def __init__(self):
        repo={"id":gate.REPOSITORY_ID,"full_name":gate.REPO}
        self.run={"id":123,"run_attempt":1,"event":"workflow_dispatch","head_branch":"main",
                  "head_sha":CTX["sourceCommit"],"name":gate.WORKFLOW,"path":gate.WORKFLOW_PATH,
                  "status":"in_progress","conclusion":None,"repository":repo,"head_repository":repo}
        self.envelopes={};self.records={};self.jobs=[];self.artifacts=[];self.archives={}
        step_names=("Verify native host architecture and source","Compile and test exact native model product",
                    "Build and verify unsigned installer","Recheck exact release reservation after native work",
                    gate.ENCRYPT_STEP,gate.UPLOAD_STEP,gate.RECORD_STEP)
        for n,t in enumerate(gate.TARGETS):
            jid=1000+n;aid=2000+n
            body=b"age-encryption.org/v1\n"+bytes(range(256))*3+t.encode()
            archive=zip_bytes(t+".age",body)
            envelope={"schema":"pixh-age-custody-v1","phase":"unsigned-target","target":t,**CTX,
                      "handoffSha256":digest(t.encode()),"asset":f"Pixh-1.0.1-{t}.{gate.ARTIFACT_EXTENSIONS[t]}",
                      "ciphertext":t+".age","ciphertextBytes":len(body),"ciphertextSha256":digest(body),
                      "recipientSha256":RECIPIENT,"ageVersion":gate.AGE_VERSION,"ageSha256":PINS[t],
                      "publicationAuthorized":False}
            record={"schema":"pixh-encrypted-actions-artifact-v1",
                    **{k:CTX[k] for k in ("sourceCommit","sourceTree","runId","runAttempt")},
                    "target":t,"artifactName":gate.expected_name(CTX,t),"artifactId":aid,
                    "artifactSha256":digest(archive),"envelopeSha256":digest(gate.canonical(envelope))}
            self.envelopes[jid]=envelope;self.records[jid]=record
            self.jobs.append({"id":jid,"name":f"Verify unsigned installer ({t})",
                              "run_id":123,"head_sha":CTX["sourceCommit"],"head_branch":"main","workflow_name":gate.WORKFLOW,
                              "status":"completed","conclusion":"success","labels":[gate.RUNNERS[t][0]],
                              "steps":[{"name":s,"number":i+1,"status":"completed","conclusion":"success"}
                                       for i,s in enumerate(step_names)]})
            self.artifacts.append({"id":aid,"name":record["artifactName"],"size_in_bytes":len(archive),
                       "digest":"sha256:"+digest(archive),"expired":False,
                       "archive_download_url":gate.API+f"/actions/artifacts/{aid}/zip",
                       "workflow_run":{"id":123,"repository_id":gate.REPOSITORY_ID,"head_repository_id":gate.REPOSITORY_ID,
                                       "head_branch":"main","head_sha":CTX["sourceCommit"]}})
            self.archives[aid]=archive

    def json(self,path):
        if path in ("/actions/runs/123","/actions/runs/123/attempts/1"):
            return self.run
        if path=="/actions/runs/123/attempts/1/jobs?per_page=100":
            return {"total_count":len(self.jobs),"jobs":self.jobs}
        if path=="/actions/runs/123/artifacts?per_page=100":
            return {"total_count":len(self.artifacts),"artifacts":self.artifacts}
        raise AssertionError("unexpected API route")
    def read(self,path,*,blob=False):
        assert blob
        _,_,_,jid,_,n,_=path.split("/")
        jid,n=int(jid),int(n)
        if n==5:
            prefix,rec=gate.ENVELOPE_MARKER,self.envelopes[jid]
        elif n==7:
            prefix,rec=gate.ARTIFACT_MARKER,self.records[jid]
        else:
            raise AssertionError("wrong step")
        return b"2027-01-01T00:00:00.123Z "+prefix.encode()+gate.canonical(rec)
    def archive(self,aid,dest,size,dig):
        b=self.archives[aid]
        if (len(b),digest(b))!=(size,dig):
            raise gate.IntakeError("fake-archive-digest")
        with dest.open("xb") as f:f.write(b)


class IntakeTests(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root=Path(self.tmp.name).resolve()

    def collect(self, api):
        return gate.collect(api,CTX,PINS,RECIPIENT,self.root/"intake")

    def test_exact_four_target_control_plane_and_one_ciphertext(self):
        api=FakeApi()
        receipt=self.collect(api)
        root=self.root/"intake"
        self.assertTrue(receipt["encryptedOnly"])
        self.assertFalse(receipt["publicationAuthorized"])
        self.assertFalse(receipt["signingAuthorized"])
        self.assertEqual(set(x.name for x in (root/"ciphertext").iterdir()),{t+".age" for t in gate.TARGETS})
        for n,t in enumerate(gate.TARGETS):
            env=api.envelopes[1000+n]
            self.assertEqual((root/"trusted"/f"{t}.envelope.json").read_bytes(),gate.canonical(env))
            self.assertEqual(digest((root/"ciphertext"/(t+".age")).read_bytes()),env["ciphertextSha256"])
        self.assertEqual(json.loads((root/"trusted/handoff-digests.json").read_bytes()),
                         {t:digest(t.encode()) for t in gate.TARGETS})
        self.assertEqual(len(receipt["targets"]),4)

    def test_wrong_context_job_marker_and_artifact_refuse(self):
        mutations=[
          lambda a:a.run.update(run_attempt=2),
          lambda a:a.run.update(head_sha="0"*40),
          lambda a:a.jobs[0].update(conclusion="failure"),
          lambda a:a.jobs[0]["steps"][4].update(conclusion="skipped"),
          lambda a:a.jobs[0].update(labels=["self-hosted",gate.RUNNERS[gate.TARGETS[0]][0]]),
          lambda a:a.jobs[0].update(head_sha="0"*40),
          lambda a:a.jobs.append(dict(a.jobs[0],id=9999)),
          lambda a:a.envelopes[1000].update(runAttempt="2"),
          lambda a:a.envelopes[1000].update(ageSha256="0"*64),
          lambda a:a.records[1000].update(envelopeSha256="0"*64),
          lambda a:a.records[1000].update(artifactId=2001),
          lambda a:a.artifacts[0].update(digest="sha256:"+"0"*64),
          lambda a:a.artifacts[0].update(expired=True),
          lambda a:a.artifacts.append(dict(a.artifacts[0],id=9999)),
          lambda a:a.artifacts[0]["workflow_run"].update(head_sha="0"*40),
        ]
        for mutate in mutations:
            api=FakeApi();mutate(api)
            with self.subTest(mutation=mutate),self.assertRaises(gate.IntakeError):
                self.collect(api)
            self.assertFalse((self.root/"intake").exists())

    def test_log_duplicates_and_untrusted_text(self):
        e=FakeApi().envelopes[1000]
        line=gate.ENVELOPE_MARKER.encode()+gate.canonical(e)
        for raw in (line+line,b"echo '"+line+b"'",line.replace(b'"schema":',b'"schema":"duplicate","schema":')):
            with self.assertRaises(gate.IntakeError):
                gate.marker(raw,gate.ENVELOPE_MARKER)

    def test_archive_member_and_hidden_data_rejected(self):
        t=gate.TARGETS[0];body=b"age-encryption.org/v1\n"+bytes(range(256))*3+t.encode()
        e=FakeApi().envelopes[1000]
        bad=[zip_bytes("../"+t+".age",body),zip_bytes(t+".age",body,extra="receipt.json"),
             zip_bytes(t+".age",body,mode=stat.S_IFLNK|0o777),
             zip_bytes(t+".age",body)+b"secret-trailer",b"prefix"+zip_bytes(t+".age",body),
             zip_bytes(t+".age",b"wrong"),zip_bytes(t+".age",body+b"oversize")]
        for n,data in enumerate(bad):
            ar=self.root/f"{n}.zip";ar.write_bytes(data)
            dest=self.root/f"test{n}";dest.mkdir()
            with self.subTest(n=n),self.assertRaises((gate.IntakeError,zipfile.BadZipFile)):
                gate.unpack_ciphertext(ar,dest/(t+".age"),e)
        # Ciphertext is incompressible; repeated fixture bytes intentionally
        # exceed the ratio guard and must not stand in for a real ZIP.
        z=self.root/"compressed.zip"
        z.write_bytes(zip_bytes(t+".age",body,compression=zipfile.ZIP_DEFLATED))
        out=self.root/"ratio-refused";out.mkdir()
        with self.assertRaises(gate.IntakeError):
            gate.unpack_ciphertext(z,out/(t+".age"),e)
        randomlike=b"".join(hashlib.sha256(i.to_bytes(4,"little")).digest() for i in range(64))
        z=self.root/"compressed-valid.zip"
        z.write_bytes(zip_bytes(t+".age",randomlike,compression=zipfile.ZIP_DEFLATED))
        out=self.root/"valid";out.mkdir()
        gate.unpack_ciphertext(z,out/(t+".age"),dict(e,ciphertextBytes=len(randomlike),
                                                     ciphertextSha256=digest(randomlike)))
        self.assertEqual((out/(t+".age")).read_bytes(),randomlike)

    def test_streaming_zip_descriptor_and_cipher_format_guard(self):
        t=gate.TARGETS[0]
        body=b"age-encryption.org/v1\n"+bytes(range(256))*3+t.encode()
        class NonSeekable(io.BytesIO):
            def seek(self,*args):raise OSError("not seekable")
        buf=NonSeekable()
        with zipfile.ZipFile(buf,"w",compression=zipfile.ZIP_STORED) as z:
            z.writestr(t+".age",body)
        archive=self.root/"streaming.zip";archive.write_bytes(buf.getvalue())
        out=self.root/"descriptor";out.mkdir()
        gate.unpack_ciphertext(archive,out/(t+".age"),FakeApi().envelopes[1000])
        self.assertEqual((out/(t+".age")).read_bytes(),body)
        api=FakeApi();fake=b"plaintext-not-age"
        envelope=api.envelopes[1000]
        envelope.update(ciphertextBytes=len(fake),ciphertextSha256=digest(fake))
        archive=zip_bytes(t+".age",fake)
        api.archives[2000]=archive
        api.records[1000].update(artifactSha256=digest(archive),envelopeSha256=digest(gate.canonical(envelope)))
        api.artifacts[0].update(size_in_bytes=len(archive),digest="sha256:"+digest(archive))
        with self.assertRaisesRegex(gate.IntakeError,"cipher-format"):
            self.collect(api)
        self.assertFalse((self.root/"intake").exists())

    def test_archive_byte_change_and_stale_recheck_fail_closed(self):
        api=FakeApi();api.archives[2000]=api.archives[2000]+b"x"
        with self.assertRaises(gate.IntakeError):self.collect(api)
        self.assertFalse((self.root/"intake").exists())
        api=FakeApi();base=api.json;calls=0
        def stale(path):
            nonlocal calls
            if path=="/actions/runs/123":
                calls+=1
                if calls==2:return dict(api.run,run_attempt=2)
            return base(path)
        api.json=stale
        with self.assertRaises(gate.IntakeError):self.collect(api)
        self.assertFalse((self.root/"intake").exists())

    def test_redirect_hosts_and_never_send_token_to_blob(self):
        self.assertTrue(gate.approved_blob_redirect("https://production.blob.core.windows.net/x?sig=private"))
        self.assertTrue(gate.approved_blob_redirect("https://pipelines.actions.githubusercontent.com/x?a=1"))
        for url in ("http://production.blob.core.windows.net/x","https://evil.example/x",
                    "https://production.blob.core.windows.net.evil.example/x",
                    "https://u@production.blob.core.windows.net/x","https://api.github.com/x",
                    "https://production.blob.core.windows.net:8443/x"):
            self.assertFalse(gate.approved_blob_redirect(url))
        a=gate.ActionsRead("synthetic-not-real")
        calls=[]
        class Response(io.BytesIO):
            status=200
        def fake(req,timeout):
            calls.append((req.full_url,dict(req.header_items())))
            if len(calls)==1:
                raise gate.urllib.error.HTTPError(req.full_url,302,"",{"Location":"https://production.blob.core.windows.net/object?sig=synthetic"},None)
            return Response(b"ciphertext")
        with patch.object(a._opener,"open",side_effect=fake):
            self.assertEqual(a.read("/actions/jobs/123/steps/5/logs",blob=True),b"ciphertext")
        self.assertIn("Authorization",calls[0][1])
        self.assertNotIn("Authorization",calls[1][1])
        self.assertNotIn("X-github-api-version",calls[1][1])

    def test_keys_refused_and_exact_local_context(self):
        with self.assertRaises(gate.IntakeError):gate.no_keys({"PIXH_HANDOFF_AGE_IDENTITY":""})
        with self.assertRaises(gate.IntakeError):gate.no_keys({"TAURI_SIGNING_PRIVATE_KEY":""})
        overlay=self.root/"apps/desktop/src-tauri/tauri.model-runtime-overlay.json"
        overlay.parent.mkdir(parents=True);overlay.write_bytes(b"synthetic-overlay")
        env={"GITHUB_ACTIONS":"true","CI":"true","RUNNER_ENVIRONMENT":"github-hosted","RUNNER_OS":"Linux",
             "RUNNER_ARCH":"X64","GITHUB_REPOSITORY":gate.REPO,"GITHUB_REPOSITORY_ID":str(gate.REPOSITORY_ID),
             "GITHUB_EVENT_NAME":"workflow_dispatch","GITHUB_REF":"refs/heads/main","GITHUB_JOB":"sign",
             "GITHUB_WORKFLOW":gate.WORKFLOW,"GITHUB_WORKFLOW_REF":gate.REPO+"/"+gate.WORKFLOW_PATH+"@refs/heads/main",
             "GITHUB_SHA":CTX["sourceCommit"],"GITHUB_WORKFLOW_SHA":CTX["sourceCommit"],"GITHUB_RUN_ID":"123","GITHUB_RUN_ATTEMPT":"1"}
        evt={"inputs":{"intent":gate.INTENT,"source_commit":CTX["sourceCommit"],"tag":"v1.0.1","targets":"all"}}
        def git(*args):return CTX["sourceCommit"]+"\n"+CTX["sourceTree"]+"\n" if args[0]=="rev-parse" else ""
        got=gate.hosted_context(env,CTX["sourceCommit"],CTX["sourceTree"],self.root,evt,git)
        self.assertEqual(got,dict(CTX,overlaySha256=digest(b"synthetic-overlay")))
        for key,v in (("GITHUB_JOB","build"),("GITHUB_RUN_ATTEMPT","01"),("GITHUB_REF","refs/tags/v1.0.1")):
            with self.assertRaises(gate.IntakeError):gate.hosted_context(dict(env,**{key:v}),CTX["sourceCommit"],CTX["sourceTree"],self.root,evt,git)


if __name__ == "__main__":
    unittest.main()
