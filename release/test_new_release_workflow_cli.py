"""Check the actual release entrypoint parsers before any hosted release work.

No network, crypto, mutation, environment, subprocess, or artifact is used.
Workflow commands are parsed from checked-in source instead of repeating their
switches in a separately maintained synthetic list.
"""
import argparse
import importlib
from pathlib import Path
import re
import shlex
import sys
import unittest
from unittest.mock import patch

WORKFLOW=Path(__file__).resolve().parents[1]/".github/workflows/new-release.yml"
TARGETS=("linux-x64","windows-x64","macos-x64","macos-arm64")
ENTRYPOINTS=frozenset((
    "publish_v102","export_unsigned_release","native_smoke_ci",
    "private_product_build","private_candidate","hosted_encrypted_target",
    "hosted_protected_signer","actions_ciphertext_intake","encrypted_handoff",
    "signing_handoff","sign_verified_candidate","hosted_protected_publisher",
))


class ParsedWithoutExecution(BaseException):
    """Stop immediately after real argparse, including broad Exception handlers."""
    def __init__(self, namespace):
        self.namespace=namespace


def workflow_invocations(source):
    joined=re.sub(r"\\\r?\n[ \t]*"," ",source)
    for line in joined.splitlines():
        match=re.search(r"\bpython(?:3)?[ \t]+release/([a-z_][a-z_0-9]*)\.py(?:[ \t]+|$)",line)
        if not match:
            continue
        name=match[1]
        tail=line[match.end():]
        if line[:match.start()].endswith("$("):
            # Only the two reviewed check-tag/matrix command substitutions.
            if not tail.endswith(')"'):
                raise AssertionError("unreviewed Python command substitution")
            tail=tail[:-2]
        variants=TARGETS if re.search(r"\$(?:target|PIXH_TARGET_PLATFORM)\b",tail) else ("linux-x64",)
        for target in variants:
            tail_for_target=re.sub(r"\$(?:target|PIXH_TARGET_PLATFORM)\b",target,tail)
            words=shlex.split(tail_for_target)
            # Only shell-side piping/redirecting after the Python invocation.
            if "|" in words:
                words=words[:words.index("|")]
            if ">" in words:
                words=words[:words.index(">")]
            yield name,words


def parse_actual_entrypoint(module,args):
    original=argparse.ArgumentParser.parse_args
    def stop_after_parse(parser,*a,**kw):
        parsed=original(parser,*a,**kw)
        raise ParsedWithoutExecution(parsed)
    # The reviewed main functions create/parse their argparse parser before
    # performing any operation. Raise even if the CLI catches Exception.
    with patch.object(sys,"argv",[module.__name__+".py",*args]), \
         patch.object(argparse.ArgumentParser,"parse_args",stop_after_parse):
        try:
            module.main()
        except ParsedWithoutExecution as stopped:
            return stopped.namespace
    raise AssertionError("entrypoint did not pass through actual argparse")


class NewReleaseWorkflowCliTests(unittest.TestCase):
    def test_actual_new_workflow_all_python_entrypoint_arguments(self):
        seen=set()
        count=0
        for name,args in workflow_invocations(WORKFLOW.read_text(encoding="utf-8")):
            with self.subTest(module=name,args=args):
                self.assertIn(name,ENTRYPOINTS,"new release Python command needs review")
                parsed=parse_actual_entrypoint(importlib.import_module(name),args)
                seen.add(name)
                count+=1
                if name=="actions_ciphertext_intake":
                    self.assertEqual(parsed.intent,"publish-new-v1.0.2")
                    self.assertNotIn("--version",args)
                if name in ("encrypted_handoff","signing_handoff","sign_verified_candidate"):
                    self.assertEqual(parsed.version,"1.0.2")
        self.assertEqual(seen,ENTRYPOINTS)
        self.assertEqual(count,57,"explicit reviewed workflow argv coverage changed")

    def test_legacy_and_new_collector_have_one_intent_authority(self):
        module=importlib.import_module("actions_ciphertext_intake")
        common=["--expected-source","a"*40,"--expected-tree","b"*40,
                "--recipient-sha256","c"*64,"--age-digests-json","/fixture/age.json",
                "--output","/fixture/intake"]
        self.assertEqual(parse_actual_entrypoint(module,common).intent,"encrypt-replacement-v1.0.1")
        self.assertEqual(parse_actual_entrypoint(module,common+["--intent","publish-new-v1.0.2"]).intent,
                         "publish-new-v1.0.2")
        # The exact prior broken invocation must still fail closed.
        with patch.object(sys,"stderr"),self.assertRaises(SystemExit):
            parse_actual_entrypoint(module,common+["--intent","publish-new-v1.0.2","--version","1.0.2"])


if __name__=="__main__":
    unittest.main()
