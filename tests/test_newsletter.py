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
        expected = f"{NEWSLETTER_URL.rstrip('/')}/subscribe"
        self.assertIn(expected, out.getvalue())
        self.assertNotIn("//subscribe", out.getvalue())
        self.assertTrue(expected.startswith("https://") and "/p/intermux/subscribe" in expected)

    def test_the_window_and_the_android_app_use_the_same_address(self):
        for path in ("rust/intermux-ui/src/newsletter.rs",
                     "android/app/src/main/java/io/github/rishibhati/intermux/news/Newsletter.kt"):
            with self.subTest(path):
                source = (ROOT / path).read_text(encoding="utf-8")
                match = re.search(r'PROJECT_URL(?:: &str)? = "([^"]+)"', source)
                self.assertIsNotNone(match)
                self.assertEqual(match.group(1), NEWSLETTER_URL)

    def test_website_form_matches_bydel_v1_subscribe_contract(self):
        ts = (ROOT / "website/lib/newsletter.ts").read_text(encoding="utf-8")
        form = (ROOT / "website/components/NewsletterForm.tsx").read_text(encoding="utf-8")
        self.assertIn("${projectUrl}/v1/subscribe", ts)
        self.assertIn("${projectUrl}/v1/subscribe", form)
        for code in ("check_email", "done", "invalid_email", "disposable_email",
                     "rate_limited", "signup_closed", "project_paused",
                     "unknown_project", "challenge_required"):
            self.assertIn(f'"{code}"', ts)
        self.assertIn('name="hp"', form)
        self.assertIn('platform: "website"', ts)
        self.assertIn('source: "website"', ts)


if __name__ == "__main__":
    unittest.main()
