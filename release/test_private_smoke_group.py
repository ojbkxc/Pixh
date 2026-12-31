"""Actual Linux orphan/zombie lifecycle tests for private smoke launcher."""
import subprocess
import sys
import textwrap
import unittest
from pathlib import Path


@unittest.skipUnless(sys.platform == "linux", "Linux child subreaper semantics")
class LinuxSmokeGroupTests(unittest.TestCase):
    def rehearsal(self, source):
        # Subreaper state is process-local; never change the real unittest
        # runner's child adoption policy or touch a non-fixture process group.
        result = subprocess.run(
            [sys.executable, "-c", textwrap.dedent(source)],
            cwd=Path(__file__).parent,
            capture_output=True,
            timeout=10,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stderr.decode(errors="replace"))

    def test_leader_only_is_quiescent(self):
        self.rehearsal("""
            import subprocess, sys
            from native_smoke_ci import enable_linux_subreaper, wait_linux_group_quiescent
            enable_linux_subreaper()
            group = subprocess.Popen([sys.executable, "-c", "pass"], start_new_session=True)
            assert group.wait(timeout=3) == 0
            assert wait_linux_group_quiescent(group.pid, timeout=1) == (True, False)
        """)

    def test_already_dead_adopted_descendant_requires_reap(self):
        self.rehearsal("""
            import os, subprocess, sys
            from native_smoke_ci import enable_linux_subreaper, wait_linux_group_quiescent
            enable_linux_subreaper()
            fixture = (
                "import os; pid=os.fork(); "
                "os._exit(0) if pid==0 else "
                "os.waitid(os.P_PID,pid,os.WEXITED|os.WNOWAIT)"
            )
            group = subprocess.Popen([sys.executable, "-c", fixture], start_new_session=True)
            assert group.wait(timeout=3) == 0
            # The leader left an already-dead waitable descendant. Confirm
            # the old instantaneous killpg probe really sees the group.
            os.killpg(group.pid, 0)
            assert wait_linux_group_quiescent(group.pid, timeout=1) == (True, True)
            try:
                os.killpg(group.pid, 0)
            except ProcessLookupError:
                pass
            else:
                raise AssertionError("group remains after reaping")
        """)

    def test_live_child_is_not_killed_or_accepted_until_natural_exit(self):
        self.rehearsal("""
            import os, subprocess, sys
            from native_smoke_ci import enable_linux_subreaper, wait_linux_group_quiescent
            enable_linux_subreaper()
            rd, wr = os.pipe()
            fixture = (
                "import os,sys; fd=int(sys.argv[1]); pid=os.fork(); "
                "os._exit(0) if pid else (os.read(fd,1), os._exit(0))"
            )
            group = subprocess.Popen(
                [sys.executable, "-c", fixture, str(rd)],
                start_new_session=True,
                pass_fds=(rd,),
            )
            os.close(rd)
            try:
                assert group.wait(timeout=3) == 0
                # Real child is still blocked on its inherited pipe. No
                # timeout duration may turn that live process into success.
                assert wait_linux_group_quiescent(group.pid, timeout=.10) == (False, False)
                os.killpg(group.pid, 0)
                assert os.write(wr, b"x") == 1
            finally:
                os.close(wr)
            # It exits naturally after the explicit fixture release; no
            # signal-to-pass or skip of the final group-absence assertion.
            assert wait_linux_group_quiescent(group.pid, timeout=2) == (True, True)
        """)


if __name__ == "__main__":
    unittest.main()
