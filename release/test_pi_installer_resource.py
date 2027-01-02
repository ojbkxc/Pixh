import hashlib
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest

from private_notice_resources import PI_ARCHIVE, verify_pi_resource


class PiInstallerResourceTests(unittest.TestCase):
    def test_installed_pi_requires_exact_bytes_for_the_selected_build(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            archive = root / PI_ARCHIVE
            expected = b"expected zip"
            plan = SimpleNamespace(pi_archive=(len(expected),hashlib.sha256(expected).hexdigest()))
            verify_pi_resource(root, SimpleNamespace())
            with self.assertRaises(ValueError):
                verify_pi_resource(root, plan)
            archive.write_bytes(expected)
            verify_pi_resource(root, plan)
            for altered in (b"", b"unexpected", expected[::-1]):
                archive.write_bytes(altered)
                with self.assertRaises(ValueError):
                    verify_pi_resource(root, plan)
