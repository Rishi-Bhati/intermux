"""The cleaning cases that the Linux, Windows and Android tests share."""

from __future__ import annotations

import json
import time
import unittest
from pathlib import Path

from intermux.report_clean import Cleaner

CASES = json.loads((Path(__file__).parent / "data" / "report_cleaning.json").read_text(encoding="utf-8"))


def _cleaner(case: dict) -> Cleaner:
    return Cleaner(case.get("home"), case.get("users", ()), case.get("hosts", ()),
                   case.get("networks", ()), case.get("carriers", ()))


class SharedCases(unittest.TestCase):
    def test_texts(self) -> None:
        for case in CASES["texts"]:
            with self.subTest(case["name"]):
                cleaner = _cleaner(case)
                for text in case["in"]:
                    cleaner.learn(text)
                self.assertEqual([cleaner.clean(text) for text in case["in"]], case["out"])

    def test_file_names(self) -> None:
        for case in CASES["file_names"]:
            with self.subTest(case["name"]):
                cleaner = _cleaner(case)
                self.assertEqual([cleaner.file_name(name) for name in case["in"]], case["out"])


class LongTexts(unittest.TestCase):
    def test_a_long_text_does_not_hang_the_report(self) -> None:
        size = 256 * 1024
        texts = {piece: piece * (size // len(piece)) for piece in (
            "x", "a", "1", ":", "\\", "@", "token=\"\\", "/Users/", "a@", "1.", "ssid=", "eyJ-", "eyJ.", "%2Fhome%2F", "%2F",
            "/media/", "0200.")}
        texts["many names"] = "".join(f"ssid=name{n} name{n}\n" for n in range(size // 20))
        start = time.monotonic()
        for name, text in texts.items():
            with self.subTest(name):
                began = time.monotonic()
                cleaner = Cleaner("/home/mira", ["mira"], ["desk"])
                cleaner.learn(text)
                cleaner.clean(text)
                self.assertLess(time.monotonic() - began, 10)
        self.assertLess(time.monotonic() - start, 40)

    def test_names_beyond_the_limit_are_still_replaced_after_their_key(self) -> None:
        text = "ssid=null;" * 500 + "".join(f"ssid=name{n};" for n in range(500))
        cleaner = Cleaner(networks=["Den"])
        cleaner.learn(text)
        self.assertNotIn("name", cleaner.clean(text))
        self.assertEqual(cleaner.clean("Den name1 name499"), "NETWORK-501 NETWORK-2 name499")


if __name__ == "__main__":
    unittest.main()
