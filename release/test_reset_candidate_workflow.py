"""Static workflow guards, no GitHub dispatch or native execution."""
from pathlib import Path
import re
import unittest

from reset_candidate_selection import VERIFY_JOB,BUILD_STEPS


class Tests(unittest.TestCase):
    def test_candidate_only_manual_read_permissions_and_exact_steps(self):
        path=Path(__file__).resolve().parent.parent/".github/workflows/reset-v101-candidate.yml"
        text=path.read_text(encoding="utf-8")
        on=text.split("\non:\n",1)[1].split("\npermissions:",1)[0]
        self.assertIn("  workflow_dispatch:",on)
        self.assertNotRegex(on,r"(?m)^  (push|pull_request|schedule|workflow_run|release):")
        self.assertIn("permissions:\n  contents: read\n  actions: read\n",text)
        jobs=text.split("\njobs:\n",1)[1]
        self.assertEqual(re.findall(r"(?m)^  ([a-z_]+):$",jobs),["verify","build"])
        self.assertNotIn("secrets.",text)
        self.assertNotIn("contents: write",text)
        self.assertNotRegex(text,r"gh release|git push|publish_v102\.py|sign_verified_candidate\.py")
        self.assertIn("name: "+VERIFY_JOB,text)
        for name in ("Evaluate exact owner reset candidate intent",
                     "Validate exact source and preserved old release baseline",
                     "Run release and workspace verification",*BUILD_STEPS):
            self.assertEqual(text.count("- name: "+name+"\n"),1)
        self.assertIn("--reset-team-product --system-install",text)
        self.assertIn("--require-reset-team-product-installed",text)
        self.assertNotIn("--model-runtime-product",text)
        self.assertIn("retention-days: 1",text)
        self.assertIn("overwrite: false",text)
        self.assertEqual(text.count("uses: actions/upload-artifact@"),1)
        self.assertIn("path: ${{ runner.temp }}/pixh-reset-encrypted-output/${{ matrix.platform }}.age",text)
        self.assertIn("PIXH_RESET_READ_TOKEN: ${{ github.token }}",text)
        self.assertEqual(text.count("PIXH_RESET_READ_TOKEN: ${{ github.token }}"),3)
        self.assertEqual(text.count("python release/reset_candidate_preflight.py"),3)
        offline=text.split("- name: Run release and workspace verification",1)[1].split("\n  build:",1)[0]
        self.assertIn("unset PIXH_RESET_INTENT PIXH_SIGNING_INTENT GITHUB_WORKFLOW GITHUB_WORKFLOW_REF",offline)


if __name__=="__main__":unittest.main()
