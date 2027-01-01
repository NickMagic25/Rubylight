"""Checks of the release steps that need neither a Mac nor the signing certificate."""
import io
import unittest

import package
import release


class MacRelease(unittest.TestCase):
    def problems(self, **changed):
        wanted = package.info("8.4.0")
        values = dict(info=wanted, wanted=wanted, certificate=release.CERTIFICATE, team=None, private=[])
        return release.problems(**values | changed)

    def test_only_the_release_certificate_is_published(self):
        self.assertEqual(self.problems(), [])
        for other in ("none", "00" * 32):
            self.assertIn(other, self.problems(certificate=other)[0])
        self.assertEqual(self.problems(certificate="00" * 32, team="ABCDE12345"), [])

    def test_wrong_version_and_test_identifier_are_refused(self):
        self.assertEqual(len(self.problems(info=package.info("8.3.0"))), 1)
        self.assertEqual(len(self.problems(info=package.info("8.4.0", package.bundle_id("-")))), 1)

    def test_the_builders_home_folder_is_refused(self):
        self.assertIn("rubylight-host", self.problems(private=["rubylight-host"])[0])

    def test_secrets_need_both_lines(self):
        self.assertEqual(release.read_secrets(io.StringIO("word\nY2VydA==\n")),
                         {"MACOS_CERTIFICATE_PASSWORD": "word", "MACOS_CERTIFICATE_P12": "Y2VydA=="})
        for incomplete in ("", "word\n", "\nY2VydA==\n"):
            with self.assertRaises(ValueError):
                release.read_secrets(io.StringIO(incomplete))


if __name__ == "__main__":
    unittest.main()
