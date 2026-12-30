from __future__ import annotations

import logging
import os
import stat
import sys
import tempfile
import unittest
from unittest import mock

from intermux.errors import SystemCommandError
from intermux.system import commands

PY = sys.executable
LOGGER = "intermux.system.commands"


class RunTests(unittest.TestCase):
    def test_success_captures_stdout(self):
        res = commands.run([PY, "-c", "print('hi')"])
        self.assertTrue(res.ok)
        self.assertEqual(res.returncode, 0)
        self.assertEqual(res.stdout, "hi\n")
        self.assertEqual(res.argv, [PY, "-c", "print('hi')"])

    def test_nonzero_exit_is_not_raised(self):
        res = commands.run([PY, "-c", "import sys; sys.exit(3)"])
        self.assertEqual(res.returncode, 3)
        self.assertFalse(res.ok)

    def test_missing_binary(self):
        res = commands.run(["intermux-no-such-binary-xyz"])
        self.assertEqual(res.returncode, 127)
        self.assertIn("command not found: intermux-no-such-binary-xyz", res.stderr)

    def test_timeout_returns_124(self):
        res = commands.run([PY, "-c", "import time; time.sleep(10)"], timeout=0.5)
        self.assertEqual(res.returncode, 124)
        self.assertFalse(res.ok)

    def test_input_text_is_sent_to_stdin(self):
        code = "import sys; sys.stdout.write(sys.stdin.read().upper())"
        res = commands.run([PY, "-c", code], input_text="abc")
        self.assertEqual(res.stdout, "ABC")

    def test_stdin_is_empty_without_input(self):
        res = commands.run([PY, "-c", "import sys; print(repr(sys.stdin.read()))"])
        self.assertEqual(res.stdout, "''\n")

    def test_env_replaces_environment(self):
        code = "import os; print(os.environ.get('INTERMUX_T'), 'HOME' in os.environ)"
        res = commands.run([PY, "-c", code], env={"INTERMUX_T": "42"})
        self.assertEqual(res.stdout, "42 False\n")

    def test_env_none_inherits_environment(self):
        key = "INTERMUX_TEST_INHERIT"
        os.environ[key] = "yes"
        try:
            res = commands.run([PY, "-c", f"import os; print(os.environ.get('{key}'))"])
        finally:
            del os.environ[key]
        self.assertEqual(res.stdout, "yes\n")

    def test_argv_must_be_list_of_str(self):
        with self.assertRaises(TypeError):
            commands.run("true")
        with self.assertRaises(TypeError):
            commands.run(["true", 1])
        with self.assertRaises(TypeError):
            commands.run(None)

    def test_tuple_argv_accepted(self):
        res = commands.run((PY, "-c", "print(1)"))
        self.assertEqual(res.stdout, "1\n")

    def test_failure_logs_warning(self):
        with self.assertLogs(LOGGER, level="WARNING"):
            commands.run([PY, "-c", "import sys; sys.exit(2)"])

    def test_tolerated_failure_logs_debug_only(self):
        code = "import sys; sys.stderr.write('Cannot find device'); sys.exit(1)"
        with self.assertLogs(LOGGER, level="DEBUG") as cm:
            res = commands.run([PY, "-c", code], tolerate=["Cannot find device"])
        self.assertEqual(res.returncode, 1)
        self.assertTrue(all(rec.levelno == logging.DEBUG for rec in cm.records))


class RunCheckedTests(unittest.TestCase):
    def test_success_returns_result(self):
        res = commands.run_checked([PY, "-c", "print('ok')"])
        self.assertEqual(res.stdout, "ok\n")

    def test_failure_raises_with_result(self):
        code = "import sys; sys.stderr.write('boom'); sys.exit(4)"
        with self.assertRaises(SystemCommandError) as cm:
            commands.run_checked([PY, "-c", code])
        self.assertEqual(cm.exception.result.returncode, 4)
        self.assertIn("boom", str(cm.exception))

    def test_missing_binary_raises(self):
        with self.assertRaises(SystemCommandError) as cm:
            commands.run_checked(["intermux-no-such-binary-xyz"])
        self.assertEqual(cm.exception.result.returncode, 127)

    def test_tolerated_failure_does_not_raise(self):
        code = "import sys; sys.stderr.write('Cannot find device'); sys.exit(1)"
        res = commands.run_checked([PY, "-c", code], tolerate=["Cannot find device"])
        self.assertEqual(res.returncode, 1)

    def test_untolerated_stderr_still_raises(self):
        code = "import sys; sys.stderr.write('other problem'); sys.exit(1)"
        with self.assertRaises(SystemCommandError):
            commands.run_checked([PY, "-c", code], tolerate=["Cannot find device"])


class JsonCmdTests(unittest.TestCase):
    def test_parses_json(self):
        self.assertEqual(commands.json_cmd([PY, "-c", "print('[1, 2]')"]), [1, 2])

    def test_invalid_json_returns_empty_list(self):
        with self.assertLogs(LOGGER, level="WARNING"):
            self.assertEqual(commands.json_cmd([PY, "-c", "print('not json')"]), [])

    def test_failure_returns_empty_list(self):
        self.assertEqual(commands.json_cmd([PY, "-c", "import sys; sys.exit(1)"]), [])


class WhichTests(unittest.TestCase):
    def test_finds_common_tool(self):
        self.assertIsNotNone(commands.which("sh"))

    def test_missing_tool_is_none(self):
        self.assertIsNone(commands.which("intermux-no-such-binary-xyz"))


    def test_fallback_dir_used_when_not_on_path(self):
        with tempfile.TemporaryDirectory() as d:
            exe = os.path.join(d, "intermux-fake-tool")
            with open(exe, "w") as fh:
                fh.write("#!/bin/sh\n")
            os.chmod(exe, os.stat(exe).st_mode | stat.S_IXUSR)
            with mock.patch.object(commands, "FALLBACK_DIRS", (d,)):
                self.assertEqual(commands.which("intermux-fake-tool"), exe)

    def test_missing_everywhere_returns_none(self):
        with tempfile.TemporaryDirectory() as d:
            with mock.patch.object(commands, "FALLBACK_DIRS", (d,)):
                self.assertIsNone(commands.which("intermux-fake-tool"))


class DesktopEnvTests(unittest.TestCase):
    def test_unfrozen_environment_is_copied_unchanged(self):
        env = {"LD_LIBRARY_PATH": "/opt/lib", "HOME": "/home/u"}
        with mock.patch.object(sys, "frozen", False, create=True):
            self.assertEqual(commands.desktop_env(env), env)

    def test_frozen_bundle_paths_are_removed_and_original_restored(self):
        env = {"LD_LIBRARY_PATH": "/usr/lib/intermux/_internal", "LD_LIBRARY_PATH_ORIG": "/opt/lib",
               "TCL_LIBRARY": "/usr/lib/intermux/_internal/_tcl_data", "_PYI_APPLICATION_HOME_DIR": "x",
               "HOME": "/home/u"}
        with mock.patch.object(sys, "frozen", True, create=True), \
             mock.patch.object(sys, "_MEIPASS", "/usr/lib/intermux/_internal", create=True):
            out = commands.desktop_env(env)
        self.assertEqual(out, {"LD_LIBRARY_PATH": "/opt/lib", "HOME": "/home/u"})

    def test_frozen_without_original_drops_library_path(self):
        env = {"LD_LIBRARY_PATH": "/tmp/_MEI123", "HOME": "/home/u"}
        with mock.patch.object(sys, "frozen", True, create=True), \
             mock.patch.object(sys, "_MEIPASS", "/tmp/_MEI123", create=True):
            self.assertEqual(commands.desktop_env(env), {"HOME": "/home/u"})

    def test_run_uses_clean_env_with_ld_library_path_and_orig(self):
        code = (
            "import json, os; "
            "print(json.dumps({k: os.environ.get(k) for k in "
            "('LD_LIBRARY_PATH', 'LD_LIBRARY_PATH_ORIG', '_PYI_APPLICATION_HOME_DIR')}))"
        )
        fake_env = dict(os.environ)
        fake_env["LD_LIBRARY_PATH"] = "/usr/lib/intermux/_internal"
        fake_env["LD_LIBRARY_PATH_ORIG"] = "/opt/user-libs"
        fake_env["_PYI_APPLICATION_HOME_DIR"] = "/usr/lib/intermux/_internal"
        with mock.patch.dict(os.environ, fake_env, clear=True), \
             mock.patch.object(sys, "frozen", True, create=True), \
             mock.patch.object(sys, "_MEIPASS", "/usr/lib/intermux/_internal", create=True):
            res = commands.run([PY, "-c", code])
        self.assertTrue(res.ok)
        import json
        self.assertEqual(
            json.loads(res.stdout),
            {"LD_LIBRARY_PATH": "/opt/user-libs", "LD_LIBRARY_PATH_ORIG": None, "_PYI_APPLICATION_HOME_DIR": None},
        )

    def test_run_uses_clean_env_with_only_ld_library_path(self):
        code = (
            "import json, os; "
            "print(json.dumps({k: os.environ.get(k) for k in ('LD_LIBRARY_PATH', 'LD_LIBRARY_PATH_ORIG')}))"
        )
        fake_env = dict(os.environ)
        fake_env["LD_LIBRARY_PATH"] = "/usr/lib/intermux/_internal"
        fake_env.pop("LD_LIBRARY_PATH_ORIG", None)
        with mock.patch.dict(os.environ, fake_env, clear=True), \
             mock.patch.object(sys, "frozen", True, create=True), \
             mock.patch.object(sys, "_MEIPASS", "/usr/lib/intermux/_internal", create=True):
            res = commands.run([PY, "-c", code])
        self.assertTrue(res.ok)
        import json
        self.assertEqual(json.loads(res.stdout), {"LD_LIBRARY_PATH": None, "LD_LIBRARY_PATH_ORIG": None})

    def test_run_preserves_explicit_custom_env_even_when_frozen(self):
        code = "import os; print(os.environ.get('LD_LIBRARY_PATH'), os.environ.get('CUSTOM_VAR'))"
        with mock.patch.object(sys, "frozen", True, create=True), \
             mock.patch.object(sys, "_MEIPASS", "/usr/lib/intermux/_internal", create=True):
            res = commands.run([PY, "-c", code], env={"LD_LIBRARY_PATH": "/special/lib", "CUSTOM_VAR": "ok"})
        self.assertTrue(res.ok)
        self.assertEqual(res.stdout, "/special/lib ok\n")

    def test_direct_subprocess_callers_pass_clean_env(self):
        from intermux import daemon_client
        from intermux.helper import client as helper_client
        from intermux.system import passwordless

        for extra, expected_ld in [
            ({"LD_LIBRARY_PATH": "/usr/lib/intermux/_internal", "LD_LIBRARY_PATH_ORIG": "/opt/lib"}, "/opt/lib"),
            ({"LD_LIBRARY_PATH": "/usr/lib/intermux/_internal"}, None),
        ]:
            fake_env = {"PATH": os.environ.get("PATH", ""), "HOME": "/home/u", **extra}
            with mock.patch.dict(os.environ, fake_env, clear=True), \
                 mock.patch.object(sys, "frozen", True, create=True), \
                 mock.patch.object(sys, "_MEIPASS", "/usr/lib/intermux/_internal", create=True):
                ok_proc = mock.Mock(returncode=0, stdout='{"ok": true, "data": {}}', stderr="")
                with mock.patch.object(helper_client, "helper_command", return_value=["pkexec", "intermux", "helper"]), \
                     mock.patch("subprocess.run", return_value=ok_proc) as run_mock:
                    helper_client.call("status")
                passed = run_mock.call_args.kwargs["env"]
                self.assertEqual(passed.get("LD_LIBRARY_PATH"), expected_ld)
                self.assertNotIn("LD_LIBRARY_PATH_ORIG", passed)

                pw_proc = mock.Mock(returncode=0, stdout="ok\n", stderr="")
                with mock.patch.object(passwordless, "toggle_command", return_value=["pkexec", "toggle", "on"]), \
                     mock.patch("subprocess.run", return_value=pw_proc) as run_mock:
                    passwordless.set_from_gui(True)
                passed = run_mock.call_args.kwargs["env"]
                self.assertEqual(passed.get("LD_LIBRARY_PATH"), expected_ld)
                self.assertNotIn("LD_LIBRARY_PATH_ORIG", passed)

                with mock.patch.object(daemon_client, "socket_path", return_value="/tmp/fake.sock"), \
                     mock.patch.object(daemon_client, "_can_connect", side_effect=[False, True]), \
                     mock.patch.object(daemon_client, "daemon_binary", return_value="/usr/lib/intermux/intermuxd"), \
                     mock.patch("subprocess.Popen") as popen_mock:
                    self.assertTrue(daemon_client.ensure_daemon(timeout=0.5))
                passed = popen_mock.call_args.kwargs["env"]
                self.assertEqual(passed.get("LD_LIBRARY_PATH"), expected_ld)
                self.assertNotIn("LD_LIBRARY_PATH_ORIG", passed)


class OpenWithDesktopTests(unittest.TestCase):
    def _opener(self, directory, name, body):
        path = os.path.join(directory, name)
        with open(path, "w") as fh:
            fh.write("#!/bin/sh\n" + body + "\n")
        os.chmod(path, os.stat(path).st_mode | stat.S_IEXEC)
        return path

    def _patched_which(self, mapping):
        return mock.patch.object(commands, "which", side_effect=lambda name: mapping.get(name))

    def test_does_not_wait_for_a_long_lived_child(self):
        # A browser started by xdg-open keeps running; the opener must still return promptly.
        with tempfile.TemporaryDirectory() as d:
            opener = self._opener(d, "xdg-open", "sleep 30 &\nexit 0")
            with self._patched_which({"xdg-open": opener}):
                import time
                start = time.monotonic()
                res = commands.open_with_desktop("https://example.invalid/", timeout=5.0)
                self.assertLess(time.monotonic() - start, 3.0)
        self.assertTrue(res.ok)

    def test_falls_back_to_gio_when_xdg_open_fails(self):
        with tempfile.TemporaryDirectory() as d:
            bad = self._opener(d, "xdg-open", "exit 4")
            good = self._opener(d, "gio", '[ "$1" = open ] || exit 9')
            with self._patched_which({"xdg-open": bad, "gio": good}), \
                 self.assertLogs(LOGGER, logging.WARNING):
                res = commands.open_with_desktop("/tmp")
        self.assertTrue(res.ok)
        self.assertEqual(res.argv, [good, "open", "/tmp"])

    def test_reports_failure_when_every_opener_fails(self):
        with tempfile.TemporaryDirectory() as d:
            bad = self._opener(d, "xdg-open", "exit 4")
            with self._patched_which({"xdg-open": bad}), self.assertLogs(LOGGER, logging.WARNING):
                res = commands.open_with_desktop("/tmp")
        self.assertEqual(res.returncode, 4)
        self.assertIn("exited with status 4", res.stderr)

    def test_no_opener_installed(self):
        with self._patched_which({}):
            res = commands.open_with_desktop("/tmp")
        self.assertEqual(res.returncode, commands.NOT_FOUND_RETURNCODE)
        self.assertIn("xdg-utils", res.stderr)

    def test_running_opener_counts_as_handed_over(self):
        with tempfile.TemporaryDirectory() as d:
            slow = self._opener(d, "xdg-open", "exec sleep 5")
            with self._patched_which({"xdg-open": slow}):
                res = commands.open_with_desktop("/tmp", timeout=0.3)
        self.assertTrue(res.ok)


if __name__ == "__main__":
    unittest.main()
