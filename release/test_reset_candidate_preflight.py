"""Offline GET-only reset preflight tests; no live credential or HTTP."""
import copy
import io
import json
import os
from unittest import TestCase,main
from unittest.mock import patch

import reset_candidate_preflight as gate
import reset_candidate_policy as p
from test_reset_candidate_policy import fixture,FakeApi,ref,SOURCE,TREE,TIP
from test_reset_candidate_selection import test_context


class Response(io.BytesIO):
    status=200
    headers={}
    def __init__(self,url,value):
        super().__init__(p.canonical(value));self.url=url
    def geturl(self):return self.url


class Tests(TestCase):
    def test_get_only_paths_and_token_scope(self):
        ctx=p.candidate_context(*fixture())
        c=gate.ResetRead("synthetic-read-token",ctx)
        with patch.object(c._opener,"open",side_effect=lambda req,timeout:Response(req.full_url,{})) as op:
            self.assertEqual(c.get("/git/ref/heads/main"),{})
            req=op.call_args.args[0]
            self.assertEqual(req.get_method(),"GET")
            self.assertEqual(req.get_header("Authorization"),"Bearer synthetic-read-token")
            for path in ("/releases","/git/refs","/actions/runs/999","/compare/other..."+TIP,
                         "/git/ref/tags/v9.9.9","/repos/other/path","/git/commits/"+"f"*40):
                with self.subTest(path=path),self.assertRaises(ValueError):c.get(path)
            self.assertEqual(op.call_count,1)

    def make(self,job="verify",attempt="1",target=None):
        ctx=p.candidate_context(*fixture(job,attempt,target))
        api=FakeApi()
        run={"id":int(ctx["runId"]),"run_attempt":int(attempt),"name":p.WORKFLOW,
             "path":p.WORKFLOW_PATH,"event":"workflow_dispatch","head_branch":"main",
             "head_sha":SOURCE,"status":"in_progress","conclusion":None,
             "actor":{"id":p.OWNER_ID,"login":p.OWNER},
             "triggering_actor":{"id":p.OWNER_ID,"login":p.OWNER},
             "repository":{"id":p.REPO_ID,"full_name":p.REPO},
             "head_repository":{"id":p.REPO_ID,"full_name":p.REPO}}
        api.routes["/actions/runs/"+ctx["runId"]]=run
        api.routes["/actions/runs/"+ctx["runId"]+"/attempts/1/jobs?per_page=100"]=test_context()[2]
        api.routes["/git/ref/heads/main"]=ref(SOURCE)
        api.routes["/git/commits/"+SOURCE]={"sha":SOURCE,"tree":{"sha":TREE}}
        return api,ctx

    def test_preserve_both_old_releases_and_later_descendant_only(self):
        baseline=p.pinned_baseline();real_digest=p.metadata_digest
        def metadata(r):
            # Synthetic historical v1.0.1 body only; v1.0.2 fixture digest real.
            if r["id"]==505612377 and r["body"]=="synthetic old body":
                return baseline["releases"][0]["metadataSha256"]
            return real_digest(r)
        with patch.object(p,"metadata_digest",side_effect=metadata):
            api,ctx=self.make()
            result=gate.preflight(api,ctx)
            self.assertEqual([r["assetCount"] for r in result["baseline"]["releases"]],[5,9])
            self.assertFalse(result["publicationAuthorized"])
            api.routes["/git/ref/heads/main"]=ref(TIP)
            with self.assertRaisesRegex(ValueError,"initial-main-moved"):
                gate.preflight(api,ctx)
            api,ctx=self.make("build","2","linux-x64")
            api.routes["/git/ref/heads/main"]=ref(TIP)
            api.routes["/compare/"+SOURCE+"..."+TIP]={
                "base_commit":{"sha":SOURCE},"merge_base_commit":{"sha":SOURCE},
                "status":"ahead","ahead_by":1,"behind_by":0,"total_commits":1,
                "commits":[{"sha":TIP}]}
            self.assertEqual(gate.preflight(api,ctx)["source"]["observedMain"],TIP)
            api.routes["/releases/506660190"]["draft"]=True
            with self.assertRaises(ValueError):gate.preflight(api,ctx)

    def test_cli_removes_read_token_before_local_admission(self):
        ctx=p.candidate_context(*fixture())
        with patch.dict(os.environ,{"PIXH_RESET_READ_TOKEN":"synthetic"},clear=True), \
             patch.object(gate,"local_admission",side_effect=lambda: self.assertNotIn("PIXH_RESET_READ_TOKEN",os.environ) or ctx), \
             patch.object(gate,"ResetRead") as api,patch.object(gate,"preflight",return_value={}), \
             patch("builtins.print") as printed:
            self.assertEqual(gate.main(),0)
            self.assertEqual(api.call_args.args[0],"synthetic")
            self.assertTrue(any(x.args[0].startswith(gate.ADMISSION_MARKER) for x in printed.call_args_list))


if __name__=="__main__":main()
