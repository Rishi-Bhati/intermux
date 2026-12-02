"""The native UI's unprivileged boundary and launch routing."""
from __future__ import annotations

import io
import json
import socket
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

from intermux import __main__ as entry, gui_bridge, state
from intermux.errors import ValidationError
from intermux.system.procs import Proc
from intermux.system.netinfo import Address, Interface


class BridgeProtocolTests(unittest.TestCase):
    def test_batch_uses_existing_helper_validation_and_disallows_injected_environment(self):
        req = {"v": 1, "id": 7, "op": "batch", "args": {"ops": [
            {"op": "bind", "iface": "wlan0", "app": "/usr/bin/firefox"},
            {"op": "adopt", "iface": "enp3s0", "app": "/usr/bin/sleep"},
        ]}}
        request_id, op, args = gui_bridge._parse_request(req)
        self.assertEqual((request_id, op), (7, "batch"))
        self.assertEqual([item["op"] for item in args["ops"]], ["bind", "adopt"])
        self.assertEqual(args["ops"][0]["running_policy"], "ask")
        req["args"]["ops"][0]["env"] = {"DISPLAY": ":500"}
        with self.assertRaisesRegex(ValidationError, "bridge supplies"):
            gui_bridge._parse_request(req)

    def test_only_explicit_operations_and_boolean_force_are_accepted(self):
        for op, args in [
            ("command", {"argv": ["anything"]}),
            ("snapshot", {"force": "yes"}),
            ("stop_app", {"iface": "wlan0", "app": "/usr/bin/firefox", "unexpected": True}),
        ]:
            with self.subTest(op=op, args=args), self.assertRaises(ValidationError):
                gui_bridge._parse_request({"v": 1, "id": 9, "op": op, "args": args})
        self.assertEqual(gui_bridge._parse_request({"v": 1, "id": 10, "op": "snapshot",
                                                    "args": {"force": True}}),
                         (10, "snapshot", {"force": True}))

    def test_ownership_and_remembered_interfaces(self):
        iface = Interface("wlan0", "wifi", True, "up", ["UP"], None, 1500,
                          [Address("inet", "192.168.1.4", 24, None, "global")], True, ["192.168.1.1"])
        other_user = state.Binding("wlan0", "/usr/bin/other", "other", "ns_other", "10.200.3.0/24",
                                   1003, 1003, uid=2000)
        own = state.Binding("usb0", "/usr/bin/mine", "mine", "ns_mine", "10.200.4.0/24", 1004, 1004,
                            uid=1000)
        data = state.State(subnets={"usb0": "10.200.4.0/24"}, bindings=[other_user, own])
        service = gui_bridge._Service(lambda _: None, threading.Event())
        with patch.object(gui_bridge.os, "getuid", return_value=1000), \
             patch.object(gui_bridge.netinfo, "list_interfaces", return_value=[iface]) as scan, \
             patch.object(gui_bridge.state, "load_state", return_value=data), \
             patch.object(gui_bridge.procs, "list_procs", return_value=[]), \
             patch.object(gui_bridge.procs, "netns_inode", return_value=None), \
             patch.object(gui_bridge.traffic, "read_counters", return_value={}), \
             patch.object(gui_bridge.deps, "missing_required", return_value=[Mock(tool="pkexec")]):
            result = service.snapshot()
            service.snapshot()
            self.assertEqual(scan.call_count, 1)
            service.snapshot(force=True)
            self.assertEqual(scan.call_count, 2)
        self.assertEqual([(item["name"], item["state"]) for item in result["interfaces"]],
                         [("wlan0", "up"), ("usb0", "missing")])
        self.assertEqual([item["name"] for item in result["bindings"]], ["mine"])
        self.assertEqual(result["dependencies"], ["pkexec"])
        self.assertTrue(result["interfaces"][1]["has_namespace"])

    def test_a_sibling_in_the_same_namespace_does_not_keep_a_stopped_app_running(self):
        own = state.Binding("eth0", "/usr/bin/firefox", "Firefox", "ns", "10.200.3.0/24",
                            1003, 1003, pid=101, uid=1000)
        stopped = state.Binding("eth0", "/usr/bin/other", "Other", "ns", "10.200.3.0/24",
                                1003, 1003, pid=102, uid=1000)
        data = state.State(bindings=[own, stopped])
        table = [Proc(101, 1, "firefox", 1000, own.app, 123),
                 Proc(104, 101, "renderer", 1000, "/usr/bin/renderer", 123)]
        with patch.object(gui_bridge.procs, "list_procs", return_value=table) as scan, \
             patch.object(gui_bridge.procs, "netns_inode", return_value=123):
            result = gui_bridge._bindings(data, 1000)
        scan.assert_called_once()
        self.assertEqual([(row["running"], row["pids"]) for row in result],
                         [(True, [101, 104]), (False, [])])

    def test_running_apps_counts_matching_processes_from_one_table(self):
        table = [Proc(201, 1, "firefox", gui_bridge.os.getuid(), "/usr/bin/firefox", None),
                 Proc(202, 1, "bash", gui_bridge.os.getuid(), "/usr/bin/bash", None)]
        with patch.object(gui_bridge.procs, "list_procs", return_value=table) as scan:
            result = gui_bridge._running_apps(["/usr/bin/firefox", "/usr/bin/other"])
        scan.assert_called_once()
        self.assertEqual(result, {"/usr/bin/firefox": 1, "/usr/bin/other": 0})

    def test_publishes_desktop_entry_icon_from_xdg_export(self):
        entry = gui_bridge.desktop_entries.AppEntry(
            "Example", "Description", "com.example.Client", ["/opt/example"],
            "/share/example.desktop", "/opt/example", True, "",
        )
        with tempfile.TemporaryDirectory() as directory:
            asset = Path(directory, "icons/hicolor/scalable/apps/com.example.Client.svg")
            asset.parent.mkdir(parents=True)
            asset.write_text('<svg xmlns="http://www.w3.org/2000/svg"/>')
            with patch.dict(gui_bridge.os.environ, {"XDG_DATA_DIRS": directory}):
                self.assertEqual(gui_bridge._app_entry(entry, False)["icon"], str(asset))

    def test_stdio_can_take_snapshots_during_a_mutation_and_stops_on_eof(self):
        release = threading.Event()
        waiting = threading.Event()

        def operate(_self, op, _args):
            if op == "batch":
                waiting.set()
                self.assertTrue(release.wait(4))
                return [{"ok": True, "data": {}}, {"ok": False, "error": {"message": "Route unavailable"}}]
            return {"interfaces": []}

        peer, server = socket.socketpair()
        self.addCleanup(peer.close)
        self.addCleanup(server.close)
        peer.settimeout(5)
        source = server.makefile("rb")
        output = server.makefile("wb", buffering=0)
        self.addCleanup(source.close)
        self.addCleanup(output.close)
        peer_input = peer.makefile("rb")
        self.addCleanup(peer_input.close)

        def send(request_id, op, args):
            req = {"v": 1, "id": request_id, "op": op, "args": args}
            peer.sendall((json.dumps(req) + "\n").encode())

        with patch.object(gui_bridge._Service, "connect_daemon"), patch.object(gui_bridge._Service, "run", operate):
            service = threading.Thread(target=gui_bridge._serve, args=(source, output), daemon=True)
            service.start()
            try:
                send(1, "batch", {"ops": [{"op": "bind", "iface": iface, "app": "/usr/bin/test"}
                                          for iface in ("wlan0", "eth0")]})
                self.assertTrue(waiting.wait(4))
                send(2, "snapshot", {})
                snapshot = json.loads(peer_input.readline())
                self.assertEqual(snapshot, {"v": 1, "id": 2, "result": {"interfaces": []}})
                release.set()
                batch = json.loads(peer_input.readline())
                self.assertEqual(batch["id"], 1)
                self.assertEqual([row["ok"] for row in batch["result"]], [True, False])
            finally:
                release.set()
                peer.shutdown(socket.SHUT_WR)
                service.join(timeout=5)
            self.assertFalse(service.is_alive())

    def test_eof_finishes_a_route_change_in_flight_before_the_bridge_exits(self):
        release = threading.Event()
        waiting = threading.Event()
        finished = []

        def operate(_self, op, _args):
            waiting.set()
            self.assertTrue(release.wait(4))
            finished.append(op)
            return {"recorded": True}

        peer, server = socket.socketpair()
        self.addCleanup(peer.close)
        self.addCleanup(server.close)
        peer.settimeout(5)
        source = server.makefile("rb")
        output = server.makefile("wb", buffering=0)
        self.addCleanup(source.close)
        self.addCleanup(output.close)
        peer_input = peer.makefile("rb")
        self.addCleanup(peer_input.close)

        with patch.object(gui_bridge._Service, "connect_daemon"), patch.object(gui_bridge._Service, "run", operate):
            service = threading.Thread(target=gui_bridge._serve, args=(source, output), daemon=True)
            service.start()
            try:
                req = {"v": 1, "id": 4, "op": "stop_app", "args": {"iface": "wlan0", "app": "/usr/bin/test"}}
                peer.sendall((json.dumps(req) + "\n").encode())
                self.assertTrue(waiting.wait(4))
                # The window closes while the action is still waiting (on a polkit prompt, say).
                peer.shutdown(socket.SHUT_WR)
                service.join(timeout=0.3)
                self.assertTrue(service.is_alive())
                release.set()
                reply = json.loads(peer_input.readline())
                service.join(timeout=5)
            finally:
                release.set()
            self.assertFalse(service.is_alive())
            self.assertEqual(finished, ["stop_app"])
            self.assertEqual(reply, {"v": 1, "id": 4, "result": {"recorded": True}})

    def test_stray_prints_and_child_output_go_to_stderr_not_the_protocol(self):
        code = (
            "import os, sys\n"
            "from intermux import gui_bridge\n"
            "def serve(source, output):\n"
            "    print('stray print')\n"
            "    os.system('echo child output')\n"
            "    output.write(b'{}\\n')\n"
            "gui_bridge._serve = serve\n"
            "sys.exit(gui_bridge.main())\n"
        )
        result = subprocess.run([sys.executable, "-c", code], cwd=Path(__file__).resolve().parents[1],
                                stdin=subprocess.DEVNULL, capture_output=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, b"{}\n")
        self.assertIn(b"stray print", result.stderr)
        self.assertIn(b"child output", result.stderr)

    def test_bridge_rejects_root_independently(self):
        with patch.object(gui_bridge.os, "getuid", return_value=0), \
             patch.object(gui_bridge.sys, "stderr", io.StringIO()) as stderr:
            self.assertEqual(gui_bridge.main(), 1)
        self.assertIn("regular user", stderr.getvalue())


class GuiDispatchTests(unittest.TestCase):
    def test_default_starts_native_and_falls_back_for_any_failure_before_the_first_frame(self):
        cases = [
            (75, False, 33, True), (101, False, 33, True), (-11, False, 33, True),
            (1, True, 1, False), (0, False, 0, False), (0, True, 0, False),
        ]
        for native_status, presented, expected, fallback in cases:
            with self.subTest(status=native_status, presented=presented), \
                 patch.dict(entry.os.environ, {"INTERMUX_GUI": "auto"}), \
                 patch.object(entry, "_native_gui", return_value=Path("/test/intermux-ui")), \
                 patch.object(entry, "_display_gpu_without_vulkan", return_value=None), \
                 patch.object(entry, "_raise_gui", return_value=False), \
                 patch.object(entry, "_run_native", return_value=(native_status, presented)) as run, \
                 patch.object(entry.sys, "stderr", io.StringIO()), \
                 patch("intermux.ui.app.main", return_value=33) as tk:
                self.assertEqual(entry._launch_gui(), expected)
                self.assertEqual(run.call_args.args[0], Path("/test/intermux-ui"))
                self.assertEqual(tk.called, fallback)

    def test_explicit_rune_mode_never_falls_back(self):
        with patch.dict(entry.os.environ, {"INTERMUX_GUI": "rune"}), \
             patch.object(entry, "_native_gui", return_value=Path("/test/intermux-ui")), \
             patch.object(entry, "_raise_gui", return_value=False), \
             patch.object(entry, "_run_native", return_value=(101, False)), \
             patch("intermux.ui.app.main", return_value=33) as tk:
            self.assertEqual(entry._launch_gui(), 101)
            self.assertFalse(tk.called)

    def test_native_ui_reports_its_first_frame_through_the_ready_pipe(self):
        with tempfile.TemporaryDirectory() as directory:
            for body, presented in [('printf 1 >&"$INTERMUX_UI_READY_FD"; exit 3', True), ("exit 101", False)]:
                script = Path(directory, "intermux-ui")
                script.write_text(f"#!/bin/sh\n{body}\n")
                script.chmod(0o755)
                with self.subTest(body=body):
                    self.assertEqual(entry._run_native(script, dict(entry.os.environ)),
                                     (3 if presented else 101, presented))

    def test_hybrid_gpu_without_a_display_vulkan_driver_skips_rune(self):
        def machine(root, cards, icds):
            drm = Path(root, "drm")
            for name, vendor, boot in cards:
                device = drm / name / "device"
                device.mkdir(parents=True)
                (device / "vendor").write_text(vendor + "\n")
                if boot is not None:
                    (device / "boot_vga").write_text(boot + "\n")
            (drm / "card1-eDP-1").mkdir(parents=True)
            icd = Path(root, "icd.d")
            icd.mkdir()
            for name in icds:
                (icd / name).write_text("{}")
            return drm, (str(icd),)

        amd_nvidia = [("card0", "0x10de", "0"), ("card1", "0x1002", "1")]
        cases = [
            (amd_nvidia, ["nvidia_icd.json"], {}, "AMD"),
            ([("card0", "0x10de", "0"), ("card1", "0x8086", "1")], ["nvidia_icd.json"], {}, "Intel"),
            (amd_nvidia, ["nvidia_icd.json", "radeon_icd.x86_64.json"], {}, None),
            (amd_nvidia, ["nvidia_icd.json"], {"WGPU_ADAPTER_NAME": "nvidia"}, None),
            ([("card0", "0x1002", "1")], [], {}, None),
            ([("card0", "0x10de", "1"), ("card1", "0x8086", None)], ["nvidia_icd.json"], {}, None),
        ]
        for cards, icds, env, expected in cases:
            with self.subTest(cards=cards, icds=icds, env=env), tempfile.TemporaryDirectory() as root:
                drm, icd_dirs = machine(root, cards, icds)
                clean = {k: v for k, v in entry.os.environ.items()
                         if k not in {"WGPU_ADAPTER_NAME", "WGPU_POWER_PREF", "VK_ICD_FILENAMES", "VK_DRIVER_FILES"}}
                with patch.dict(entry.os.environ, {**clean, **env}, clear=True):
                    self.assertEqual(entry._display_gpu_without_vulkan(drm, icd_dirs), expected)

    def test_auto_mode_opens_tk_on_such_a_hybrid_gpu(self):
        with patch.dict(entry.os.environ, {"INTERMUX_GUI": "auto"}), \
             patch.object(entry, "_native_gui", return_value=Path("/test/intermux-ui")), \
             patch.object(entry, "_display_gpu_without_vulkan", return_value="AMD"), \
             patch.object(entry, "_run_native") as run, \
             patch.object(entry.sys, "stderr", io.StringIO()) as stderr, \
             patch("intermux.ui.app.main", return_value=33):
            self.assertEqual(entry._launch_gui(), 33)
            self.assertFalse(run.called)
            self.assertIn("NVIDIA", stderr.getvalue())


if __name__ == "__main__":
    unittest.main()
