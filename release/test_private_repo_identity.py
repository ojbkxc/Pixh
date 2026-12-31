import unittest
from repo_identity import REPOSITORY, same_repository


class RepositoryIdentityTests(unittest.TestCase):
    def test_exact_case_only_alias(self):
        self.assertEqual(REPOSITORY, "ojbkxc/Pixh")
        for name in ("ojbkxc/Pixh", "ojbkxc/PIXH", "ojbkxc/pixh", "OJBKXC/Pixh"):
            self.assertTrue(same_repository(name))
        for name in (None, "other/Pixh", "ojbkxc/Pixh/", "ojbkxc/Pixh-other",
                     "https://github.com/ojbkxc/Pixh", "ojbkxc/Pıxh", "ojbkxc/Pixh "):
            self.assertFalse(same_repository(name))
