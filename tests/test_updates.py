"""Update notices: the shared rules, the state file, the request, the command line and the install markers."""

import json
import os
import re
import tempfile
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

from intermux import cli, updates

ROOT = Path(__file__).resolve().parents[1]
VECTORS = json.loads((ROOT / "tests/data/update-vectors.json").read_text(encoding="utf-8"))
MANIFEST = json.dumps(VECTORS["manifests"]["both"]).encode()


def document(case):
    """The bytes of an "accepted" or "rejected" case."""
    if "hex" in case:
        return bytes.fromhex(case["hex"])
    if "repeat" in case:
        return (case["repeat"][0] * case["repeat"][1]).encode()
    data = (case["raw"] if "raw" in case else json.dumps(case["json"])).encode()
    return data.ljust(case.get("pad_to", 0))


class RuleTests(unittest.TestCase):
    def test_versions(self):
        for case in VECTORS["versions"]:
            with self.subTest(case["text"]):
                version = updates.parse_version(case["text"])
                self.assertEqual((str(version), version.beta, version.build),
                                 (case["version"], case["beta"], case["build"]))
        for text in VECTORS["not_versions"]:
            with self.subTest(text):
                self.assertIsNone(updates.parse_version(text))

    def test_order(self):
        order = [updates.parse_version(text) for text in VECTORS["ascending"]]
        for i, left in enumerate(order):
            for j, right in enumerate(order):
                self.assertEqual(((left > right) - (left < right)), (i > j) - (i < j), f"{left} {right}")
        for left, right in VECTORS["same"]:
            self.assertEqual(updates.parse_version(left), updates.parse_version(right))

    def test_links(self):
        for url in VECTORS["links"]["good"]:
            self.assertTrue(updates.allowed_link(url), url)
        for url in VECTORS["links"]["bad"]:
            self.assertFalse(updates.allowed_link(url), url)

    def test_text(self):
        for case in VECTORS["text"]:
            self.assertEqual(updates.plain_text(case["in"]), case["out"])

    def test_manifests(self):
        for case in VECTORS["accepted"]:
            with self.subTest(case["name"]):
                updates.parse_manifest(document(case))
        for case in VECTORS["rejected"]:
            with self.subTest(case["name"]), self.assertRaises(updates.BadManifest):
                updates.parse_manifest(document(case))

    def test_picks(self):
        for case in VECTORS["picks"]:
            with self.subTest(case["name"]):
                channels = updates.parse_manifest(json.dumps(VECTORS["manifests"][case["manifest"]]).encode())
                offer = updates.pick(channels, case["platform"], case["current"], case["include_beta"], case["sdk"])
                self.assertEqual(offer and offer.key, case["offer"])
                if offer:
                    self.assertTrue(updates.allowed_link(offer.notes_url))

    def test_due(self):
        for case in VECTORS["due"]:
            with self.subTest(case["name"]):
                self.assertEqual(updates.due(case["on"], case["last_try"], case["now"]), case["due"])

    def test_commands(self):
        for case in VECTORS["commands"]:
            if case["platform"] == "linux":
                version = updates.parse_version(case["version"])
                self.assertEqual(updates.update_command(case["method"], version), case["command"])


class PublishedManifestTests(unittest.TestCase):
    """update.json in this repository, the file every copy reads."""

    def test_it_is_valid_and_complete(self):
        data = (ROOT / "update.json").read_bytes()
        channels = updates.parse_manifest(data)
        self.assertEqual(set(channels), {"stable", "beta"})
        for name, channel in json.loads(data)["channels"].items():
            self.assertRegex(channel["date"], r"^\d{4}-\d\d-\d\d$")
            self.assertEqual(channel["summary"], channels[name].summary, "the summary is shown as written")
            self.assertEqual(updates.parse_version(channel["notes_url"].rsplit("/", 1)[1]), channels[name].version)
            for entry in channel["platforms"].values():
                self.assertRegex(entry["sha256"], r"^[0-9a-f]{64}$")
                self.assertTrue(entry["asset"])


class StateTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name) / "intermux" / "updates.json"

    def test_round_trip_and_bad_files(self):
        self.assertEqual(updates.load_state(self.path), updates.State())
        state = updates.State(False, True, 5, 4, "3.0.1", MANIFEST.decode())
        updates.save_state(self.path, state)
        self.assertEqual(updates.load_state(self.path), state)
        self.assertEqual([p.name for p in self.path.parent.iterdir()], ["updates.json"])
        for text in (b"", b"{", b"[]", b"\xff\xfe", b"[" * 100_000, b'"x"',
                     b'{"check_on_open": 1, "last_try": true, "last_check": -4, "skipped": null, "manifest": {}}'):
            self.path.write_bytes(text)
            self.assertEqual(updates.load_state(self.path), updates.State(), text[:20])

    def test_a_check_is_made_once_a_day(self):
        get = mock.Mock(return_value=MANIFEST)
        with mock.patch.object(updates, "VERSION", "2.2.1"), mock.patch.object(updates.os, "geteuid", lambda: 1000):
            self.assertTrue(updates.check_on_open(self.path, 1000000, get))
            updates.check_on_open(self.path, 1000000 + 86399, get)
            self.assertEqual(get.call_count, 1)
            updates.check_on_open(self.path, 1000000 + 86400, get)
            self.assertEqual(get.call_count, 2)

    def test_a_failure_is_quiet_keeps_the_last_answer_and_counts(self):
        updates.save_state(self.path, updates.State(manifest=MANIFEST.decode(), last_check=7))
        for get in (mock.Mock(side_effect=OSError), mock.Mock(return_value=b"<html>"),
                    mock.Mock(return_value=b"\xff"), mock.Mock(side_effect=TimeoutError)):
            state, worked = updates.check(self.path, 1000, get)
            self.assertFalse(worked)
            self.assertEqual((state.last_try, state.last_check, state.manifest), (1000, 7, MANIFEST.decode()))
            self.assertEqual(updates.load_state(self.path), state)

    def test_root_and_the_switch_stop_the_check(self):
        get = mock.Mock(return_value=MANIFEST)
        with mock.patch.object(updates.os, "geteuid", lambda: 0):
            self.assertIsNone(updates.check_on_open(self.path, 1000, get))
        updates.save_state(self.path, updates.State(check_on_open=False, manifest=MANIFEST.decode()))
        with mock.patch.object(updates.os, "geteuid", lambda: 1000):
            self.assertIsNone(updates.check_on_open(self.path, 1000, get))
        get.assert_not_called()

    def test_skip_lasts_until_the_next_version(self):
        state = updates.State(manifest=MANIFEST.decode(), skipped="3.0.0")
        self.assertIsNone(state.notice("2.2.1"))
        self.assertEqual(str(state.offer("2.2.1").version), "3.0.0")
        state.skipped = "2.9.0"
        self.assertEqual(state.notice("2.2.1").key, "3.0.0")
        # After the update there is nothing left to announce.
        self.assertIsNone(state.notice("3.0.0"))

    def test_a_tampered_state_file_cannot_add_a_link(self):
        evil = MANIFEST.replace(b"https://github.com/Rishi-Bhati", b"https://evil.example/Rishi-Bhati")
        self.assertIsNone(updates.State(manifest=evil.decode()).offer("2.2.1"))

    def test_an_unwritable_folder_does_not_matter(self):
        with mock.patch.object(updates, "save_state", side_effect=PermissionError):
            state, worked = updates.check(self.path, 1000, lambda: MANIFEST)
        self.assertTrue(worked and state.manifest)


class Server(BaseHTTPRequestHandler):
    def do_GET(self):
        self.server.seen.append((self.path, dict(self.headers)))
        status, headers, body = self.server.answer
        self.send_response(status)
        for name, value in headers.items():
            self.send_header(name, value)
        self.end_headers()
        try:
            for piece in body:
                self.wfile.write(piece)
                self.wfile.flush()
                if self.server.slow:
                    time.sleep(self.server.slow)
        except OSError:
            pass

    def log_message(self, *_args):
        pass


class RequestTests(unittest.TestCase):
    def setUp(self):
        self.server = HTTPServer(("127.0.0.1", 0), Server)
        self.server.seen, self.server.slow = [], 0
        threading.Thread(target=self.server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        self.url = f"http://127.0.0.1:{self.server.server_port}/update.json"
        clean = mock.patch.dict(os.environ, {k: "" for k in ("http_proxy", "HTTP_PROXY")})
        clean.start()
        self.addCleanup(clean.stop)

    def get(self, status=200, headers=None, body=(MANIFEST,), timeout=5.0):
        self.server.answer = (status, headers or {}, body)
        return updates.fetch(self.url, timeout)

    def test_the_request_says_nothing_about_the_user(self):
        self.assertEqual(self.get(), MANIFEST)
        path, headers = self.server.seen[0]
        self.assertEqual(path, "/update.json")
        self.assertEqual(headers.pop("User-Agent"), "InterMux")
        self.assertLessEqual(set(headers), {"Host", "Accept-Encoding", "Connection"})

    def test_redirects_are_not_followed(self):
        for status in (301, 302, 307, 308):
            with self.assertRaises(OSError):
                self.get(status, {"Location": self.url + "?moved"})
        self.assertEqual(len(self.server.seen), 4)

    def test_other_answers_are_failures(self):
        for status in (204, 404, 500):
            with self.assertRaises(OSError):
                self.get(status, body=())

    def test_size_limit(self):
        with self.assertRaises(updates.BadManifest):
            self.get(body=(b" " * 1024 for _ in range(100_000)))

    def test_a_server_that_trickles_runs_out_of_time(self):
        self.server.slow = 0.05
        started = time.monotonic()
        with self.assertRaises(OSError):
            self.get(body=(b" " for _ in range(20)), timeout=0.3)
        self.assertLess(time.monotonic() - started, 3)

    def test_the_address_is_this_projects_file_over_https(self):
        self.assertEqual(updates.MANIFEST_URL,
                         "https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/update.json")


class CommandLineTests(unittest.TestCase):
    def run_cli(self, manifest, worked=True, version="2.2.1"):
        state = updates.State(manifest=manifest.decode())
        with mock.patch.object(updates, "check", return_value=(state, worked)), \
                mock.patch.object(updates.State, "offer", lambda s, _o=updates.State.offer: _o(s, version)), \
                mock.patch.object(updates, "install_method", lambda: "script"), \
                mock.patch("builtins.print") as out:
            code = cli.main(["update", "--check"])
        return code, "\n".join(str(call.args[0]) for call in out.call_args_list)

    def test_a_newer_version(self):
        code, text = self.run_cli(MANIFEST)
        self.assertEqual(code, 0)
        self.assertIn("InterMux 3.0.0 is available", text)
        self.assertIn("curl -fsSL https://intermux.me/install.sh | sh", text)
        self.assertIn("https://github.com/Rishi-Bhati/intermux/releases/tag/v3.0.0", text)

    def test_up_to_date_and_failure(self):
        self.assertIn("up to date", self.run_cli(MANIFEST, version="3.0.0")[1])
        self.assertEqual(self.run_cli(MANIFEST, worked=False)[0], 1)


class WindowTests(unittest.TestCase):
    def test_one_line_in_the_window(self):
        try:
            import tkinter as tk
            root = tk.Tk()
        except Exception as exc:
            self.skipTest(f"no display: {exc}")
        root.withdraw()
        self.addCleanup(root.destroy)
        from intermux.ui import app
        with mock.patch.object(app.InterMuxApp, "refresh_all", lambda self: None):
            window = app.InterMuxApp(root)
        window._on_update_checked(None, None)
        window._on_update_checked(None, OSError("offline"))
        self.assertFalse(window.update_link.grid_info())
        offer = updates.Offer(updates.parse_version("3.0.1"), "https://intermux.me/")
        window._on_update_checked(offer, None)
        self.assertTrue(window.update_link.grid_info())
        self.assertIn("InterMux 3.0.1 is available", window.update_link.cget("text"))
        window.worker = SimpleNamespace(submit=mock.Mock(), shutdown=lambda: None)
        window.update_link.invoke()
        self.assertEqual(window.worker.submit.call_args.args[1], "https://intermux.me/")


class InstallMarkerTests(unittest.TestCase):
    def test_the_marker_is_read_from_a_short_list(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            self.assertEqual(updates.install_method(path), "source")
            for text, method in (("script\n", "script"), ("deb", "deb"), ("; reboot", "source"), ("x" * 9999, "source")):
                (path / "install_method").write_text(text)
                self.assertEqual(updates.install_method(path), method)
        self.assertEqual(updates.install_method(), "source")

    def test_every_installer_writes_it(self):
        for name, line in (("packaging/debian/rules", r"echo deb > .*/install_method"),
                           ("packaging/arch/PKGBUILD", r"echo aur > .*/install_method"),
                           ("packaging/fedora/intermux.spec", r"echo rpm > .*/install_method"),
                           ("install.sh", r'"\$method" > "\$INSTALL_LIB/install_method"')):
            self.assertRegex((ROOT / name).read_text(), line)
        script = (ROOT / "get/install.sh").read_text()
        self.assertEqual(len(re.findall(r"env INTERMUX_INSTALL_METHOD=script bash", script)), 2)

    def test_the_windows_command_can_name_a_version(self):
        script = (ROOT / "get/install.ps1").read_text()
        self.assertIn("(Get-PlainVersion $_.tag_name) -eq $want", script)
        pattern = re.search(r"-replace '(\^[^']+)'", script).group(1)
        for tag in ("linux-v3.0.0-beta.2.1", "windows-v3.0.0-beta.2.1", "v3.0.0-beta.2.1", "3.0.0-beta.2.1"):
            self.assertEqual(re.sub(pattern, "", tag), "3.0.0-beta.2.1")


if __name__ == "__main__":
    unittest.main()
