"""Unit tests for per-card ARP isolation on shared subnets (no live network changes)."""

from __future__ import annotations

import struct
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from intermux import config, engine, state, watch
from intermux.errors import ValidationError
from intermux.system import arp, netinfo


def _iface(
    name: str,
    *,
    up: bool = True,
    cidrs: tuple[str, ...] = (),
    gateways: tuple[str, ...] = (),
    flags: tuple[str, ...] = ("UP", "BROADCAST", "MULTICAST"),
    kind: str = "wifi",
    mac: str = "aa:bb:cc:dd:ee:01",
) -> netinfo.Interface:
    addrs = []
    for cidr in cidrs:
        ip, plen = cidr.split("/")
        addrs.append(netinfo.Address(family="inet", local=ip, prefixlen=int(plen), peer=None, scope="global"))
    return netinfo.Interface(
        name=name,
        kind=kind,
        up=up,
        operstate="UP" if up else "DOWN",
        flags=list(flags),
        mac=mac,
        mtu=1500,
        addresses=addrs,
        default_route=bool(gateways),
        gateways=list(gateways),
    )


def _seed_conf(root: Path, iface: str, arp_ignore: int = 0, arp_announce: int = 0) -> Path:
    d = root / iface
    d.mkdir(parents=True, exist_ok=True)
    (d / "arp_ignore").write_text(f"{arp_ignore}\n", encoding="utf-8")
    (d / "arp_announce").write_text(f"{arp_announce}\n", encoding="utf-8")
    return d


class DecisionTests(unittest.TestCase):
    def test_two_up_cards_same_subnet_both_selected(self) -> None:
        ifaces = [
            _iface("wlan0", cidrs=("192.168.1.10/24",), gateways=("192.168.1.1",)),
            _iface("wlan1", cidrs=("192.168.1.11/24",), gateways=("192.168.1.1",)),
        ]
        self.assertEqual(arp.shared_subnet_ifaces({"wlan1"}, ifaces), {"wlan0", "wlan1"})

    def test_same_gateway_different_subnets_both_selected(self) -> None:
        ifaces = [
            _iface("eth0", cidrs=("10.0.1.2/24",), gateways=("10.0.0.1",)),
            _iface("eth1", cidrs=("10.0.2.2/24",), gateways=("10.0.0.1",)),
        ]
        self.assertEqual(arp.shared_subnet_ifaces({"eth1"}, ifaces), {"eth0", "eth1"})

    def test_macvlan_uplinks_included(self) -> None:
        ifaces = [
            _iface("macvA", kind="other", cidrs=("10.203.0.11/24",), gateways=("10.203.0.2",)),
            _iface("macvB", kind="other", cidrs=("10.203.0.12/24",), gateways=("10.203.0.2",)),
        ]
        self.assertEqual(arp.shared_subnet_ifaces({"macvB"}, ifaces), {"macvA", "macvB"})

    def test_distinct_subnets_and_gateways_not_selected(self) -> None:
        ifaces = [
            _iface("wlan0", cidrs=("192.168.1.10/24",), gateways=("192.168.1.1",)),
            _iface("usb0", cidrs=("192.168.42.10/24",), gateways=("192.168.42.1",)),
        ]
        self.assertEqual(arp.shared_subnet_ifaces({"usb0"}, ifaces), set())

    def test_down_peer_does_not_trigger(self) -> None:
        ifaces = [
            _iface("wlan0", up=False, cidrs=("192.168.1.10/24",), gateways=("192.168.1.1",)),
            _iface("wlan1", up=True, cidrs=("192.168.1.11/24",), gateways=("192.168.1.1",)),
        ]
        self.assertEqual(arp.shared_subnet_ifaces({"wlan1"}, ifaces), set())

    def test_virtual_veth_and_noarp_tunnels_excluded(self) -> None:
        ifaces = [
            _iface("wlan0", cidrs=("192.168.1.10/24",), gateways=("192.168.1.1",)),
            _iface("veth0_1a2b3c4d", kind="virtual", cidrs=("192.168.1.99/24",)),
            _iface("wg0", kind="vpn", flags=("UP", "POINTOPOINT", "NOARP"), cidrs=("192.168.1.20/24",)),
        ]
        self.assertEqual(arp.shared_subnet_ifaces({"wlan0"}, ifaces), set())

    def test_bridge_detected_by_sysfs_regardless_of_name_is_excluded(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            sys_net = Path(tmp)
            (sys_net / "lan0" / "bridge").mkdir(parents=True)
            (sys_net / "wlan0").mkdir(parents=True)
            ifaces = [
                _iface("wlan0", cidrs=("192.168.1.10/24",), gateways=("192.168.1.1",)),
                _iface("lan0", kind="other", cidrs=("192.168.1.20/24",), gateways=("192.168.1.1",)),
            ]
            self.assertEqual(arp.shared_subnet_ifaces({"wlan0"}, ifaces, sys_class_net=sys_net), set())
            self.assertEqual(arp.shared_subnet_ifaces({"lan0"}, ifaces, sys_class_net=sys_net), set())

    def test_routed_devices_respects_paused_released_and_retarget(self) -> None:
        st = state.State(
            subnets={
                "wlan0": "10.200.1.0/24",
                "wlan1": "10.200.2.0/24",
                "eth0": "10.200.3.0/24",
                "eth1": "10.200.4.0/24",
            },
            egress={
                "wlan1": "",                     # paused
                "eth0": state.DEFAULT_EGRESS,    # released
                "eth1": "usb0",                  # retargeted
            },
            adoptions=[
                state.Adoption(id="11111111", iface="macvA", app="/bin/a", app_name="a", slot=1,
                               group="intermux/adopt-11111111", mark=0x101, table=2001, priority=2001,
                               uid=1000, paused=False, egress="macvB"),
                state.Adoption(id="22222222", iface="enp0s3", app="/bin/b", app_name="b", slot=2,
                               group="intermux/adopt-22222222", mark=0x102, table=2002, priority=2002,
                               uid=1000, paused=True),
            ],
        )
        self.assertEqual(arp.routed_devices(st), {"wlan0", "usb0", "macvB"})

    def test_forbidden_names_rejected(self) -> None:
        for bad in ("all", "default", "lo", ".", "..", "../all", "eth0/arp_ignore"):
            self.assertFalse(arp.valid_iface(bad))
            with self.assertRaises(ValidationError):
                arp.read_knob(bad, "arp_ignore")
            with self.assertRaises(ValidationError):
                arp.write_knob(bad, "arp_ignore", 1)


class SyncAndRestoreTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.conf = Path(self._tmp.name)
        _seed_conf(self.conf, "all", 0, 0)
        _seed_conf(self.conf, "default", 0, 0)
        _seed_conf(self.conf, "wlan0", 0, 0)
        _seed_conf(self.conf, "wlan1", 0, 0)
        self.ifaces = [
            _iface("wlan0", cidrs=("192.168.1.10/24",), gateways=("192.168.1.1",), mac="02:00:00:00:00:01"),
            _iface("wlan1", cidrs=("192.168.1.11/24",), gateways=("192.168.1.1",), mac="02:00:00:00:00:02"),
        ]

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_sets_per_card_persists_before_write_and_announces_once(self) -> None:
        prev: dict = {}
        events: list[str] = []
        announced: list[str] = []

        def before_write() -> None:
            # Original values must already be recorded while kernel files are still untouched.
            self.assertEqual(prev, {
                "wlan0": {"arp_ignore": "0", "arp_announce": "0"},
                "wlan1": {"arp_ignore": "0", "arp_announce": "0"},
            })
            self.assertEqual((self.conf / "wlan0" / "arp_ignore").read_text().strip(), "0")
            events.append("persisted")

        changed = arp.sync(
            prev, {"wlan0", "wlan1"}, self.ifaces, conf_dir=self.conf,
            before_write=before_write,
            announcer=lambda i: (announced.append(i.name), True)[1],
        )
        self.assertTrue(changed)
        self.assertEqual(events, ["persisted"])
        self.assertEqual(announced, ["wlan0", "wlan1"])
        for card in ("wlan0", "wlan1"):
            self.assertEqual((self.conf / card / "arp_ignore").read_text().strip(), "1")
            self.assertEqual((self.conf / card / "arp_announce").read_text().strip(), "2")
        # all/ and default/ are never touched
        for global_dir in ("all", "default"):
            self.assertEqual((self.conf / global_dir / "arp_ignore").read_text().strip(), "0")
            self.assertEqual((self.conf / global_dir / "arp_announce").read_text().strip(), "0")

        # Steady-state pass does not re-announce or rewrite state.
        announced.clear()
        self.assertFalse(arp.sync(
            prev, {"wlan0", "wlan1"}, self.ifaces, conf_dir=self.conf,
            announcer=lambda i: (announced.append(i.name), True)[1],
        ))
        self.assertEqual(announced, [])

    def test_already_strict_knobs_not_lowered_or_recorded(self) -> None:
        (self.conf / "wlan0" / "arp_ignore").write_text("2\n", encoding="utf-8")
        (self.conf / "wlan0" / "arp_announce").write_text("2\n", encoding="utf-8")
        prev: dict = {}
        arp.sync(prev, {"wlan0", "wlan1"}, self.ifaces, conf_dir=self.conf, announcer=lambda _: True)
        self.assertNotIn("wlan0", prev)
        self.assertEqual((self.conf / "wlan0" / "arp_ignore").read_text().strip(), "2")
        self.assertEqual(prev, {"wlan1": {"arp_ignore": "0", "arp_announce": "0"}})

    def test_restore_puts_old_values_back_and_respects_external_changes(self) -> None:
        prev: dict = {}
        arp.sync(prev, {"wlan0", "wlan1"}, self.ifaces, conf_dir=self.conf, announcer=lambda _: True)
        # External tool changes wlan0/arp_ignore to 2 while InterMux is active.
        (self.conf / "wlan0" / "arp_ignore").write_text("2\n", encoding="utf-8")
        changed = arp.sync(prev, set(), self.ifaces, conf_dir=self.conf, announcer=lambda _: True)
        self.assertTrue(changed)
        self.assertEqual(prev, {})
        # Externally changed knob kept; untouched knobs restored.
        self.assertEqual((self.conf / "wlan0" / "arp_ignore").read_text().strip(), "2")
        self.assertEqual((self.conf / "wlan0" / "arp_announce").read_text().strip(), "0")
        self.assertEqual((self.conf / "wlan1" / "arp_ignore").read_text().strip(), "0")
        self.assertEqual((self.conf / "wlan1" / "arp_announce").read_text().strip(), "0")

    def test_vanished_interface_on_restore_is_cleanly_dropped(self) -> None:
        prev = {"gone0": {"arp_ignore": "0", "arp_announce": "0"}}
        self.assertTrue(arp.sync(prev, set(), [], conf_dir=self.conf, announcer=lambda _: True))
        self.assertEqual(prev, {})

    def test_restore_keeps_entry_on_transient_write_failure_and_retries(self) -> None:
        prev: dict = {}
        arp.sync(prev, {"wlan0", "wlan1"}, self.ifaces, conf_dir=self.conf, announcer=lambda _: True)
        real_write = arp.write_knob
        attempts = {"wlan1/arp_announce": 0}

        def fail_once(iface: str, knob: str, value: int, conf_dir: Path = arp.SYSCTL_CONF_DIR) -> bool:
            if iface == "wlan1" and knob == "arp_announce" and attempts["wlan1/arp_announce"] == 0:
                attempts["wlan1/arp_announce"] += 1
                arp.log.warning("cannot set %s=%d on %s: busy", knob, value, iface)
                return False
            return real_write(iface, knob, value, conf_dir)

        with mock.patch.object(arp, "write_knob", side_effect=fail_once), \
             self.assertLogs("intermux.system.arp", level="WARNING"):
            changed = arp.sync(prev, set(), self.ifaces, conf_dir=self.conf, announcer=lambda _: True)
        self.assertTrue(changed)
        # wlan0 and wlan1/arp_ignore were restored; wlan1/arp_announce stays queued for retry.
        self.assertEqual(prev, {"wlan1": {"arp_announce": "0"}})
        self.assertEqual((self.conf / "wlan1" / "arp_ignore").read_text().strip(), "0")
        self.assertEqual((self.conf / "wlan1" / "arp_announce").read_text().strip(), "2")

        # Next pass succeeds and clears arp_prev.
        self.assertTrue(arp.sync(prev, set(), self.ifaces, conf_dir=self.conf, announcer=lambda _: True))
        self.assertEqual(prev, {})
        self.assertEqual((self.conf / "wlan1" / "arp_announce").read_text().strip(), "0")

    def test_all_already_high_enough_skips_write_save_and_announce(self) -> None:
        (self.conf / "all" / "arp_ignore").write_text("1\n", encoding="utf-8")
        (self.conf / "all" / "arp_announce").write_text("2\n", encoding="utf-8")
        prev: dict = {}
        persisted: list[str] = []
        announced: list[str] = []
        changed = arp.sync(
            prev, {"wlan0", "wlan1"}, self.ifaces, conf_dir=self.conf,
            before_write=lambda: persisted.append("yes"),
            announcer=lambda i: (announced.append(i.name), True)[1],
        )
        self.assertFalse(changed)
        self.assertEqual(prev, {})
        self.assertEqual(persisted, [])
        self.assertEqual(announced, [])
        self.assertEqual((self.conf / "wlan0" / "arp_ignore").read_text().strip(), "0")
        self.assertEqual((self.conf / "wlan0" / "arp_announce").read_text().strip(), "0")

    def test_all_partially_high_enough_only_writes_remaining_knob(self) -> None:
        (self.conf / "all" / "arp_ignore").write_text("1\n", encoding="utf-8")
        prev: dict = {}
        arp.sync(prev, {"wlan0", "wlan1"}, self.ifaces, conf_dir=self.conf, announcer=lambda _: True)
        self.assertEqual(prev, {"wlan0": {"arp_announce": "0"}, "wlan1": {"arp_announce": "0"}})
        self.assertEqual((self.conf / "wlan0" / "arp_ignore").read_text().strip(), "0")
        self.assertEqual((self.conf / "wlan0" / "arp_announce").read_text().strip(), "2")

    def test_proxy_arp_on_all_leaves_every_card_alone_with_one_log_line(self) -> None:
        (self.conf / "all" / "proxy_arp").write_text("1\n", encoding="utf-8")
        prev: dict = {}
        announced: list[str] = []
        with self.assertLogs("intermux.system.arp", level="INFO") as cm:
            changed = arp.sync(
                prev, {"wlan0", "wlan1"}, self.ifaces, conf_dir=self.conf,
                announcer=lambda i: (announced.append(i.name), True)[1],
            )
        self.assertFalse(changed)
        self.assertEqual(prev, {})
        self.assertEqual(announced, [])
        self.assertEqual(len(cm.output), 1)
        self.assertIn("proxy_arp", cm.output[0])
        self.assertEqual((self.conf / "wlan0" / "arp_ignore").read_text().strip(), "0")
        self.assertEqual((self.conf / "wlan1" / "arp_ignore").read_text().strip(), "0")

    def test_proxy_arp_on_one_card_leaves_that_card_alone_with_one_log_line(self) -> None:
        (self.conf / "wlan0" / "proxy_arp").write_text("1\n", encoding="utf-8")
        prev: dict = {}
        announced: list[str] = []
        with self.assertLogs("intermux.system.arp", level="INFO") as cm:
            changed = arp.sync(
                prev, {"wlan0", "wlan1"}, self.ifaces, conf_dir=self.conf,
                announcer=lambda i: (announced.append(i.name), True)[1],
            )
        self.assertTrue(changed)
        self.assertEqual(len(cm.output), 1)
        self.assertIn("wlan0", cm.output[0])
        self.assertIn("proxy_arp", cm.output[0])
        self.assertEqual(prev, {"wlan1": {"arp_ignore": "0", "arp_announce": "0"}})
        self.assertEqual(announced, ["wlan1"])
        self.assertEqual((self.conf / "wlan0" / "arp_ignore").read_text().strip(), "0")
        self.assertEqual((self.conf / "wlan1" / "arp_ignore").read_text().strip(), "1")

    def test_kernel_refusal_logs_plain_line_and_continues(self) -> None:
        knob = self.conf / "wlan1" / "arp_announce"
        prev: dict = {}
        real_write = arp.write_knob

        def flaky_write(iface: str, name: str, value: int, conf_dir: Path = arp.SYSCTL_CONF_DIR) -> bool:
            if iface == "wlan1" and name == "arp_announce":
                arp.log.warning("cannot set %s=%d on %s: permission denied", name, value, iface)
                return False
            return real_write(iface, name, value, conf_dir)

        with mock.patch.object(arp, "write_knob", side_effect=flaky_write), \
             self.assertLogs("intermux.system.arp", level="WARNING") as cm:
            arp.sync(prev, {"wlan0", "wlan1"}, self.ifaces, conf_dir=self.conf, announcer=lambda _: True)
        self.assertEqual(len(cm.output), 1)
        self.assertIn("arp_announce", cm.output[0])
        # Failed knob is not kept in prev; succeeded ones are.
        self.assertEqual(prev["wlan1"], {"arp_ignore": "0"})
        self.assertEqual(knob.read_text().strip(), "0")

    def test_build_garp_frames_valid_request_and_reply(self) -> None:
        frames = arp.build_garp_frames("02:00:00:00:00:02", "192.168.1.11")
        self.assertEqual(len(frames), 2)
        for frame, expected_op in zip(frames, (1, 2)):
            self.assertEqual(len(frame), 42)
            dst, src, etype = struct.unpack("!6s6sH", frame[:14])
            self.assertEqual(dst, b"\xff" * 6)
            self.assertEqual(src, bytes.fromhex("020000000002"))
            self.assertEqual(etype, 0x0806)
            htype, ptype, hlen, plen, op, sha, spa, _tha, tpa = struct.unpack("!HHBBH6s4s6s4s", frame[14:])
            self.assertEqual((htype, ptype, hlen, plen, op), (1, 0x0800, 6, 4, expected_op))
            self.assertEqual(sha, bytes.fromhex("020000000002"))
            self.assertEqual(spa, bytes([192, 168, 1, 11]))
            self.assertEqual(tpa, bytes([192, 168, 1, 11]))
        self.assertEqual(arp.build_garp_frames("00:00:00:00:00:00", "192.168.1.11"), [])
        self.assertEqual(arp.build_garp_frames("02:00:00:00:00:02", "127.0.0.1"), [])


class EngineAndWatchLifecycleTests(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.tmp = Path(self._tmp.name)
        self.state_file = self.tmp / "state.json"
        self.conf = self.tmp / "conf"
        _seed_conf(self.conf, "wlan0", 0, 0)
        _seed_conf(self.conf, "wlan1", 0, 0)
        _seed_conf(self.conf, "eth0", 0, 0)
        _seed_conf(self.conf, "eth1", 0, 0)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_cards_coming_and_going_via_refresh_routes(self) -> None:
        st = state.State(
            subnets={"wlan1": "10.200.1.0/24"},
            bindings=[state.Binding(
                iface="wlan1", app="/usr/bin/app", app_name="app",
                namespace="ns_11111111", subnet="10.200.1.0/24", table=1001, priority=1001,
            )],
        )
        state.save_state(st, self.state_file)
        wlan1_only = [_iface("wlan1", cidrs=("192.168.1.11/24",), gateways=("192.168.1.1",))]
        both_up = [
            _iface("wlan0", cidrs=("192.168.1.10/24",), gateways=("192.168.1.1",)),
            _iface("wlan1", cidrs=("192.168.1.11/24",), gateways=("192.168.1.1",)),
        ]
        wlan0_down = [
            _iface("wlan0", up=False, cidrs=("192.168.1.10/24",), gateways=("192.168.1.1",)),
            _iface("wlan1", cidrs=("192.168.1.11/24",), gateways=("192.168.1.1",)),
        ]
        with mock.patch.object(config, "STATE_FILE", self.state_file), \
             mock.patch.object(arp, "SYSCTL_CONF_DIR", self.conf), \
             mock.patch.object(arp, "announce_interface", return_value=True) as garp, \
             mock.patch.object(engine.routing, "policy_route_present", return_value=True), \
             mock.patch.object(engine.netinfo, "list_interfaces", side_effect=[wlan1_only, both_up, wlan0_down]):
            # 1. Only wlan1 is up -> nothing touched
            engine.refresh_routes(full=False)
            self.assertEqual((self.conf / "wlan1" / "arp_ignore").read_text().strip(), "0")
            self.assertEqual(state.load_state(self.state_file).arp_prev, {})

            # 2. wlan0 comes up later -> both cards isolated and announced
            engine.refresh_routes(full=False)
            self.assertEqual((self.conf / "wlan0" / "arp_ignore").read_text().strip(), "1")
            self.assertEqual((self.conf / "wlan1" / "arp_announce").read_text().strip(), "2")
            self.assertEqual(sorted(state.load_state(self.state_file).arp_prev), ["wlan0", "wlan1"])
            self.assertEqual(garp.call_count, 2)

            # 3. wlan0 goes down -> both cards restored and arp_prev cleared
            engine.refresh_routes(full=False)
            self.assertEqual((self.conf / "wlan0" / "arp_ignore").read_text().strip(), "0")
            self.assertEqual((self.conf / "wlan1" / "arp_announce").read_text().strip(), "0")
            self.assertEqual(state.load_state(self.state_file).arp_prev, {})

    def test_crash_recovery_via_watch_and_teardown_idle(self) -> None:
        # Simulate crash leaving raised sysctls and orphaned arp_prev with no routes.
        (self.conf / "wlan0" / "arp_ignore").write_text("1\n", encoding="utf-8")
        (self.conf / "wlan0" / "arp_announce").write_text("2\n", encoding="utf-8")
        state.save_state(
            state.State(arp_prev={"wlan0": {"arp_ignore": "0", "arp_announce": "0"}}),
            self.state_file,
        )
        with mock.patch.object(config, "STATE_FILE", self.state_file), \
             mock.patch.object(arp, "SYSCTL_CONF_DIR", self.conf):
            self.assertTrue(watch._default_check())
            self.assertTrue(watch._has_routes())
            engine.teardown_idle()
        self.assertEqual((self.conf / "wlan0" / "arp_ignore").read_text().strip(), "0")
        self.assertEqual((self.conf / "wlan0" / "arp_announce").read_text().strip(), "0")
        self.assertEqual(state.load_state(self.state_file).arp_prev, {})

    def test_reset_restores_all_or_keeps_other_users_shared_subnet(self) -> None:
        for card in ("wlan0", "wlan1", "eth0", "eth1"):
            (self.conf / card / "arp_ignore").write_text("1\n", encoding="utf-8")
            (self.conf / card / "arp_announce").write_text("2\n", encoding="utf-8")
        st = state.State(
            adoptions=[
                state.Adoption(id="aaaaaaaa", iface="eth1", app="/bin/a", app_name="a", slot=1,
                               group="intermux/adopt-aaaaaaaa", mark=0x101, table=2001, priority=2001, uid=1000),
                state.Adoption(id="bbbbbbbb", iface="wlan1", app="/bin/b", app_name="b", slot=2,
                               group="intermux/adopt-bbbbbbbb", mark=0x102, table=2002, priority=2002, uid=1001),
            ],
            arp_prev={
                "wlan0": {"arp_ignore": "0", "arp_announce": "0"},
                "wlan1": {"arp_ignore": "0", "arp_announce": "0"},
                "eth0": {"arp_ignore": "0", "arp_announce": "0"},
                "eth1": {"arp_ignore": "0", "arp_announce": "0"},
            },
        )
        state.save_state(st, self.state_file)
        all_ifaces = [
            _iface("wlan0", cidrs=("192.168.1.10/24",), gateways=("192.168.1.1",)),
            _iface("wlan1", cidrs=("192.168.1.11/24",), gateways=("192.168.1.1",)),
            _iface("eth0", cidrs=("10.10.0.10/24",), gateways=("10.10.0.1",)),
            _iface("eth1", cidrs=("10.10.0.11/24",), gateways=("10.10.0.1",)),
        ]
        with mock.patch.object(config, "STATE_FILE", self.state_file), \
             mock.patch.object(arp, "SYSCTL_CONF_DIR", self.conf), \
             mock.patch.object(arp, "announce_interface", return_value=True), \
             mock.patch.object(engine.netinfo, "list_interfaces", return_value=all_ifaces), \
             mock.patch.object(engine.netns, "list_namespaces_matching", return_value=[]), \
             mock.patch.object(engine.netns, "list_veths_matching", return_value=[]), \
             mock.patch.object(engine.routing, "intermux_rules", return_value=[]), \
             mock.patch.object(engine.firewall, "list_intermux_rules", return_value=[]), \
             mock.patch.object(engine.adopt_sys, "list_nft_tables", return_value=[]), \
             mock.patch.object(engine.adopt_sys, "release_group", return_value=[]), \
             mock.patch.object(engine.adopt_sys, "remove_policy"), \
             mock.patch.object(engine.adopt_sys, "delete_nft"), \
             mock.patch.object(engine.adopt_sys, "forget_marked_connections"), \
             mock.patch.object(engine.adopt_sys, "sweep_leftovers"), \
             mock.patch.object(engine.flows, "drop_window"), \
             mock.patch.object(engine, "_remove_stale_etc_netns"):
            # User 1000 resets: eth0/eth1 restored; wlan0/wlan1 kept for user 1001.
            engine.reset(uid=1000)
            self.assertEqual((self.conf / "eth0" / "arp_ignore").read_text().strip(), "0")
            self.assertEqual((self.conf / "eth1" / "arp_announce").read_text().strip(), "0")
            self.assertEqual((self.conf / "wlan0" / "arp_ignore").read_text().strip(), "1")
            self.assertEqual(sorted(state.load_state(self.state_file).arp_prev), ["wlan0", "wlan1"])

            # Root reset (uid=None, as used by uninstall.sh): everything restored.
            engine.reset(uid=None)
            self.assertEqual((self.conf / "wlan0" / "arp_ignore").read_text().strip(), "0")
            self.assertEqual((self.conf / "wlan1" / "arp_announce").read_text().strip(), "0")
            self.assertEqual(state.load_state(self.state_file).arp_prev, {})

    def test_state_validation_rejects_bad_arp_prev_entries(self) -> None:
        parsed = state.state_from_dict({
            "arp_prev": {
                "wlan0": {"arp_ignore": "0", "arp_announce": 1, "rp_filter": "0", "bad": "x"},
                "all": {"arp_ignore": "0"},
                "default": {"arp_ignore": "0"},
                "lo": {"arp_ignore": "0"},
                "../evil": {"arp_ignore": "0"},
                "wlan1": {"arp_ignore": "notanint"},
            }
        })
        self.assertEqual(parsed.arp_prev, {"wlan0": {"arp_ignore": "0", "arp_announce": "1"}})
