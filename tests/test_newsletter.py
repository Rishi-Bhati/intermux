"""The newsletter command, and the one address every part of InterMux must share."""

from __future__ import annotations

import contextlib
import io
import re
import unittest
from pathlib import Path

from intermux import cli
from intermux.config import NEWSLETTER_URL

ROOT = Path(__file__).resolve().parents[1]


class NewsletterTests(unittest.TestCase):

    def test_the_command_prints_the_signup_page(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(cli.main(["newsletter"]), 0)
        self.assertIn(f"{NEWSLETTER_URL}/subscribe", out.getvalue())

    def test_the_window_and_the_android_app_use_the_same_address(self):
        for path in ("rust/intermux-ui/src/newsletter.rs",
                     "android/app/src/main/java/io/github/rishibhati/intermux/news/Newsletter.kt"):
            with self.subTest(path):
                source = (ROOT / path).read_text(encoding="utf-8")
                match = re.search(r'PROJECT_URL(?:: &str)? = "([^"]+)"', source)
                self.assertIsNotNone(match)
                self.assertEqual(match.group(1), NEWSLETTER_URL)


if __name__ == "__main__":
    unittest.main()
