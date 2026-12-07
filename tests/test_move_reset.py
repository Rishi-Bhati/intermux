"""Reconnect open connections when an app moves (Linux): the flow reset module and where the engine calls it.

Every system call (ss, nft, conntrack) is replaced; the only real tool used is `nft -c` (checks the syntax,
loads nothing, inside a throw-away user namespace) when it is installed."""
from __future__ import annotations

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from intermux import engine, state
from intermux.errors import InterMuxError
from intermux.restore import Link
from intermux.system import deps, flows
from intermux.system.commands import CmdResult
from intermux.system.session import UserInfo
from tests import REAL_FLOWS

USER = UserInfo(uid=1000, gid=1000, username="u", home="/home/u")
APP = "/usr/bin/firefox"
NS = "ns_00000001"

SS_HOST = """\
tcp   ESTAB      0      0        192.168.1.5:43212     93.184.216.34:443   users:(("firefox",pid=10,fd=88))
tcp   ESTAB      0      0        192.168.1.5:43213     93.184.216.34:443   users:(("other",pid=99,fd=3))
tcp   LISTEN     0      128            0.0.0.0:8080            0.0.0.0:*     users:(("firefox",pid=10,fd=9))
tcp   ESTAB      0      0          127.0.0.1:50000         127.0.0.1:631     users:(("firefox",pid=10,fd=10))
tcp   ESTAB      0      0        192.168.1.5:41000          192.168.1.1:53    users:(("firefox",pid=10,fd=11))
tcp   ESTAB      0      0 [2001:db8::5]:44000      [2001:db8::9]:443    users:(("firefox",pid=10,fd=12))
tcp   ESTAB      0      0 [::ffff:192.168.1.5]:44001  [::ffff:1.2.3.4]:80  users:(("firefox",pid=10,fd=13))
tcp   TIME-WAIT  0      0        192.168.1.5:43000     93.184.216.34:443
udp   ESTAB      0      0        192.168.1.5:55000     142.250.1.1:443     users:(("firefox",pid=10,fd=14))
udp   UNCONN     0      0            0.0.0.0:56000            0.0.0.0:*     users:(("firefox",pid=10,fd=15))
udp   UNCONN     0      0            0.0.0.0:5353             0.0.0.0:*     users:(("firefox",pid=10,fd=16))
udp   UNCONN     0      0        192.168.1.5:57000            0.0.0.0:*     users:(("firefox",pid=10,fd=17))
udp   UNCONN     0      0        224.0.0.251:5353             0.0.0.0:*     users:(("firefox",pid=10,fd=18))
udp   UNCONN     0      0               [::]:58000               [::]:*     users:(("firefox",pid=10,fd=19),("firefox",pid=11,fd=19))
"""


def ok(stdout="", stderr=""):
    return CmdResult([], 0, stdout, stderr)


def fail(stderr="x"):
    return CmdResult([], 1, "", stderr)


class ParseTests(unittest.TestCase):
    def test_lines_become_sockets_with_their_owners(self):
        socks = flows.parse_ss(SS_HOST)
        first = socks[0]
        self.assertEqual((first.proto, first.state, first.laddr, first.lport, first.raddr, first.rport, first.pids),
                         ("tcp", "ESTAB", "192.168.1.5", 43212, "93.184.216.34", 443, (10,)))
        v6 = next(s for s in socks if s.lport == 44000)
        self.assertEqual((v6.laddr, v6.raddr), ("2001:db8::5", "2001:db8::9"))
        mapped = next(s for s in socks if s.lport == 44001)
        self.assertEqual((mapped.laddr, mapped.raddr), ("192.168.1.5", "1.2.3.4"))        # IPv4 on the wire
        wild = next(s for s in socks if s.lport == 58000)
        self.assertEqual((wild.laddr, wild.raddr, wild.rport, wild.pids), ("", "", 0, (10, 11)))

    def test_odd_lines_are_skipped(self):
        self.assertEqual(flows.parse_ss("garbage\n\nu_str ESTAB 0 0 /x 1 * 2\ntcp ESTAB 0 0 nope nope\n"), [])

    def test_scoped_link_local_address_loses_its_scope(self):
        socks = flows.parse_ss("udp UNCONN 0 0 fe80::1%wlan0:40000 *:*\n")
        self.assertEqual((socks[0].laddr, socks[0].lport), ("fe80::1", 40000))


class ClassifyTests(unittest.TestCase):
    def setUp(self):
        self.flows = flows.classify(flows.parse_ss(SS_HOST), ephemeral=(32768, 60999))

    def test_connections_that_leave_the_host_are_reset(self):
        self.assertEqual(self.flows.tcp, {("192.168.1.5", 43212, "93.184.216.34", 443),
                                          ("192.168.1.5", 43213, "93.184.216.34", 443),
                                          ("2001:db8::5", 44000, "2001:db8::9", 443),
                                          ("192.168.1.5", 44001, "1.2.3.4", 80)})

    def test_listening_loopback_dns_and_time_wait_are_left_alone(self):
        ports = {t[1] for t in self.flows.tcp}
        self.assertFalse(ports & {8080, 50000, 41000, 43000})

    def test_udp_kinds(self):
        self.assertEqual(self.flows.udp_connected, {("192.168.1.5", 55000, "142.250.1.1", 443)})
        self.assertEqual(self.flows.udp_local, {("192.168.1.5", 57000)})
        self.assertEqual(self.flows.udp_ports, {56000, 58000})          # not 5353 (fixed port) or the multicast one

    def test_empty(self):
        self.assertTrue(flows.classify([]).empty())
        self.assertFalse(self.flows.empty())

    def test_host_sockets_keeps_only_the_wanted_pids(self):
        with mock.patch.object(flows.commands, "which", return_value="/usr/bin/ss"), \
             mock.patch.object(flows.commands, "run", return_value=ok(SS_HOST)) as run:
            socks = flows.host_sockets([99])
        self.assertEqual([s.lport for s in socks], [43213])
        self.assertEqual(run.call_args.args[0], ["/usr/bin/ss", "-tuanHp"])
        with mock.patch.object(flows.commands, "run") as run:
            self.assertEqual(flows.host_sockets([]), [])
        run.assert_not_called()

    def test_a_failing_ss_is_an_error(self):
        with mock.patch.object(flows.commands, "which", return_value="/usr/bin/ss"), \
             mock.patch.object(flows.commands, "run", return_value=fail("boom")), \
             self.assertRaises(InterMuxError):
            flows.host_sockets([10])

    def test_namespace_sockets_run_inside_the_namespace(self):
        with mock.patch.object(flows.commands, "which", return_value="/usr/bin/ss"), \
             mock.patch.object(flows.commands, "ip_bin", return_value="/usr/bin/ip"), \
             mock.patch.object(flows.commands, "run", return_value=ok(SS_HOST)) as run:
            flows.namespace_sockets(NS)
        self.assertEqual(run.call_args.args[0], ["/usr/bin/ip", "netns", "exec", NS, "/usr/bin/ss", "-tuanH"])
        with self.assertRaises(InterMuxError):
            flows.namespace_sockets("ns_x; reboot")


class ScriptTests(unittest.TestCase):
    def setUp(self):
        self.flows = flows.classify(flows.parse_ss(SS_HOST), ephemeral=(32768, 60999))

    def test_script_holds_the_flows_with_a_timeout_and_rejects_only_them(self):
        script = flows.reset_script(self.flows, window=120)
        self.assertIn("add element inet intermux_reset tcp4 { 192.168.1.5 . 43212 . 93.184.216.34 . 443 timeout 120s", script)
        self.assertIn("2001:db8::5 . 44000 . 2001:db8::9 . 443 timeout 120s", script)
        self.assertIn("add element inet intermux_reset udp4 { 192.168.1.5 . 55000 timeout 120s, 192.168.1.5 . 57000 timeout 120s }", script)
        self.assertIn("add element inet intermux_reset ports { 56000 timeout 120s, 58000 timeout 120s }", script)
        self.assertIn("@tcp4 reject with tcp reset", script)
        self.assertIn("@ports reject with icmpx type port-unreachable", script)
        self.assertIn("flags timeout", script)
        self.assertNotIn("drop", script)                      # nothing but the listed flows is touched

    def test_only_what_exists_is_added_and_loading_again_keeps_the_table(self):
        script = flows.reset_script(flows.FlowSet(udp_ports={40000}))
        self.assertNotIn("add element inet intermux_reset tcp4", script)
        self.assertIn("add element inet intermux_reset ports { 40000 timeout 120s }", script)
        self.assertNotIn("delete table", script)              # an earlier window is not wiped by a later move
        self.assertIn("flush chain inet intermux_reset output", script)

    def test_a_bad_address_never_reaches_the_script(self):
        with self.assertRaises(ValueError):
            flows.reset_script(flows.FlowSet(tcp={("1.2.3.4; flush ruleset", 1, "5.6.7.8", 2)}))

    def test_kill_expression(self):
        expr = flows.kill_expression(self.flows.tcp)
        self.assertIn("( src 192.168.1.5:43212 and dst 93.184.216.34:443 )", expr)
        self.assertIn("( src [2001:db8::5]:44000 and dst [2001:db8::9]:443 )", expr)
        self.assertEqual(expr.count(" or "), 3)

    @unittest.skipUnless(shutil.which("nft") and shutil.which("unshare"), "nft or unshare is not installed")
    def test_the_real_nft_accepts_the_script(self):
        script = flows.reset_script(self.flows)
        with tempfile.NamedTemporaryFile("w", suffix=".nft") as handle:
            handle.write(script)
            handle.flush()
            result = subprocess.run(["unshare", "-rn", shutil.which("nft"), "-c", "-f", handle.name],
                                    capture_output=True, text=True)
        if "Operation not permitted" in result.stderr:
            self.skipTest("user namespaces are not allowed here")
        self.assertEqual(result.returncode, 0, result.stderr)


class ResetTests(unittest.TestCase):
    """The order matters: the window first, then the abort, then the tracking entries."""

    def setUp(self):
        self.calls = []

        def run(argv, **kw):
            self.calls.append((list(argv), kw))
            return ok()

        which = {"nft": "/usr/sbin/nft", "ss": "/usr/bin/ss", "conntrack": "/usr/sbin/conntrack"}
        patches = [mock.patch.object(flows.commands, "run", side_effect=run),
                   mock.patch.object(flows.commands, "which", side_effect=lambda name: which.get(name)),
                   mock.patch.object(flows.commands, "ip_bin", return_value="/usr/bin/ip")]
        for p in patches:
            p.start()
            self.addCleanup(p.stop)
        self.which = which
        self.sample = flows.classify(flows.parse_ss(SS_HOST), ephemeral=(32768, 60999))

    def names(self):
        return [argv[0].rsplit("/", 1)[-1] if argv[0] != "/usr/bin/ip" else "ip-netns" for argv, _ in self.calls]

    def test_window_then_abort_then_conntrack(self):
        result = flows._reset(self.sample, None)
        self.assertTrue(result.aborted)
        self.assertEqual(result.flows, self.sample.count())
        names = self.names()
        self.assertEqual(names[0], "nft")
        self.assertEqual(self.calls[0][0], ["/usr/sbin/nft", "-f", "-"])
        self.assertIn("add element", self.calls[0][1]["input_text"])
        self.assertEqual(set(names[1:]), {"ss", "conntrack"})
        self.assertLess(names.index("ss"), names.index("conntrack"))
        kill = next(argv for argv, _ in self.calls if argv[0] == "/usr/bin/ss")
        self.assertEqual(kill[:2], ["/usr/bin/ss", "-K"])
        tracked = [argv for argv, _ in self.calls if argv[0] == "/usr/sbin/conntrack"]
        self.assertEqual(len(tracked), len(self.sample.tcp) + len(self.sample.udp_connected))
        self.assertIn(["/usr/sbin/conntrack", "-D", "-f", "ipv4", "-p", "tcp", "--orig-src", "192.168.1.5",
                       "--orig-port-src", "43212", "--orig-dst", "93.184.216.34", "--orig-port-dst", "443"], tracked)
        self.assertTrue(any(argv[3] == "ipv6" for argv in tracked))

    def test_without_conntrack_the_rest_still_works(self):
        del self.which["conntrack"]
        flows._reset(self.sample, None)
        self.assertNotIn("conntrack", self.names())

    def test_a_namespace_gets_its_own_table_and_its_own_ss(self):
        flows._reset(self.sample, NS)
        self.assertEqual(self.calls[0][0], ["/usr/bin/ip", "netns", "exec", NS, "/usr/sbin/nft", "-f", "-"])
        kill = next(argv for argv, _ in self.calls if "-K" in argv)
        self.assertEqual(kill[:5], ["/usr/bin/ip", "netns", "exec", NS, "/usr/bin/ss"])

    def test_sockets_are_aborted_in_batches(self):
        many = flows.FlowSet(tcp={("192.168.1.5", 30000 + i, "1.2.3.4", 443) for i in range(45)})
        flows.abort_sockets(many)
        kills = [argv for argv, _ in self.calls if "-K" in argv]
        self.assertEqual(len(kills), 3)             # 20 + 20 + 5

    def test_a_kernel_that_cannot_destroy_sockets_is_reported_not_fatal(self):
        with mock.patch.object(flows.commands, "run", return_value=ok("", "RTNETLINK answers: Operation not supported")):
            self.assertFalse(flows.abort_sockets(self.sample))

    def test_nothing_to_reset_runs_nothing(self):
        result = flows._reset(flows.FlowSet(), None)
        self.assertEqual((result.flows, self.calls), (0, []))

    def test_a_failing_nft_raises_before_anything_is_aborted(self):
        with mock.patch.object(flows.commands, "run", return_value=fail("Error: syntax")) as run, \
             self.assertRaises(InterMuxError):
            flows._reset(self.sample, None)
        self.assertEqual(run.call_count, 1)

    def test_entry_points_use_the_sockets_they_list(self):
        listing = mock.Mock(return_value=flows.parse_ss(SS_HOST))
        with mock.patch.object(flows, "host_sockets", listing):
            REAL_FLOWS["reset_host_flows"]([10])
        listing.assert_called_once_with([10])
        with mock.patch.object(flows, "namespace_sockets", listing):
            REAL_FLOWS["reset_namespace_flows"](NS)
        listing.assert_called_with(NS)

    def test_drop_window(self):
        REAL_FLOWS["drop_window"]()
        REAL_FLOWS["drop_window"](NS)
        self.assertEqual(self.calls[0][0], ["/usr/sbin/nft", "delete", "table", "inet", "intermux_reset"])
        self.assertEqual(self.calls[1][0], ["/usr/bin/ip", "netns", "exec", NS, "/usr/sbin/nft", "delete", "table",
                                            "inet", "intermux_reset"])
        self.which.pop("nft")
        REAL_FLOWS["drop_window"]()          # without nft there is nothing to drop
        self.assertEqual(len(self.calls), 2)


def binding(iface="wlan0", app=APP, **kw):
    return state.Binding(iface=iface, app=app, app_name="firefox", namespace=NS, subnet="10.200.1.0/24",
                         table=1001, priority=1001, pid=50, uid=kw.pop("uid", 1000), **kw)


def adoption(iface="wlan0", app=APP, **kw):
    return state.Adoption(id="0123456789abcdef", iface=iface, app=app, app_name="firefox", slot=1,
                          group="intermux/adopt-0123456789abcdef", mark=257, table=2001, priority=2001,
                          uid=kw.pop("uid", 1000), pids=[5], **kw)


class EngineBase(unittest.TestCase):
    def setUp(self):
        self.saved = []
        self.st = state.State(subnets={"wlan0": "10.200.1.0/24"})
        self.host = mock.Mock(return_value=flows.ResetResult(flows=3))
        self.ns = mock.Mock(return_value=flows.ResetResult(flows=2))
        self.drop = mock.Mock()
        patches = [
            mock.patch.object(engine.state, "load_state", side_effect=lambda *a: self.st),
            mock.patch.object(engine.state, "save_state", side_effect=lambda st, *a: self.saved.append(st)),
            mock.patch.object(engine, "_apply_lane"),
            mock.patch.object(engine, "_binding_live", return_value=True),
            mock.patch.object(engine, "_find_interface", return_value=mock.Mock(bindable=True, gateways=["10.0.0.1"])),
            mock.patch.object(engine, "_binding_pids", return_value=[50]),
            mock.patch.object(engine.procs, "list_procs", return_value=[]),
            mock.patch.object(engine.procs, "pids_in_netns", return_value=[]),
            mock.patch.object(engine, "_release_plumbing", return_value=[]),
            mock.patch.object(engine.adopt_sys, "read_group_pids", return_value=[5, 6]),
            mock.patch.object(engine.adopt_sys, "apply_policy"),
            mock.patch.object(engine.adopt_sys, "apply_nft"),
            mock.patch.object(engine.adopt_sys, "pause_policy"),
            mock.patch.object(engine.flows, "reset_host_flows", self.host),
            mock.patch.object(engine.flows, "reset_namespace_flows", self.ns),
            mock.patch.object(engine.flows, "drop_window", self.drop),
        ]
        for p in patches:
            p.start()
            self.addCleanup(p.stop)

    def move(self, iface, to, **kw):
        return engine.move_app(iface, APP, to, user=USER, env={}, running_policy="adopt", **kw)

    def off(self):
        self.st.user_settings = {"1000": {"reconnect_on_move": False}}


class SettingTests(unittest.TestCase):
    def test_defaults_on_and_is_stored_per_user(self):
        st = state.State()
        self.assertTrue(st.setting(1000, "reconnect_on_move"))
        self.assertTrue(st.setting(1000, "auto_restore"))
        self.assertFalse(st.setting(1000, "route_on_start"))
        st.user_settings = {"1000": {"reconnect_on_move": False}}
        self.assertFalse(st.setting(1000, "reconnect_on_move"))
        self.assertTrue(st.setting(1001, "reconnect_on_move"))

    def test_set_route_options_keeps_it_and_reports_it(self):
        with mock.patch.object(engine.state, "load_state", side_effect=lambda *a: self.st), \
             mock.patch.object(engine.state, "save_state"):
            self.st = state.State()
            out = engine.set_route_options(user=USER, reconnect_on_move=False)
            self.assertFalse(out["settings"]["reconnect_on_move"])
            engine.set_route_options(user=USER, auto_restore=False)            # leaves it alone
            self.assertFalse(self.st.setting(1000, "reconnect_on_move"))
            engine.set_route_options(user=USER, reconnect_on_move=True)
            self.assertTrue(self.st.setting(1000, "reconnect_on_move"))

    def test_flow_resets_round_trip_and_bad_entries_are_dropped(self):
        st = state.State(flow_resets={"host": 5.0, "ns:ns_00000001": 9.5})
        with tempfile.TemporaryDirectory() as d:
            path = Path(d, "state.json")
            state.save_state(st, path)
            self.assertEqual(state.load_state(path).flow_resets, {"host": 5.0, "ns:ns_00000001": 9.5})
        raw = {"flow_resets": {"host": 1, "ns:../x": 1, "other": 1, "ns:ns_00000002": "soon", "ns:ns_00000003": True}}
        self.assertEqual(state.state_from_dict(raw).flow_resets, {"host": 1.0})

    def test_nft_is_required(self):
        spec = {tool: required for tool, required, *_ in deps._TOOL_SPECS}
        self.assertTrue(spec["nft"])


class AdoptedMoveTests(EngineBase):
    def setUp(self):
        super().setUp()
        self.st.adoptions = [adoption()]

    def test_a_live_move_resets_the_apps_connections(self):
        result = self.move("wlan0", "eth0")
        self.host.assert_called_once_with([5, 6])
        self.assertEqual(result["moved_from"], "wlan0")
        self.assertNotIn("warnings", result)                    # the old warning is gone
        self.assertIn("host", self.st.flow_resets)
        self.assertGreater(self.st.flow_resets["host"], 0)
        self.assertEqual(len(self.saved), 1)

    def test_with_the_setting_off_nothing_is_reset_and_the_short_warning_stays(self):
        self.off()
        result = self.move("wlan0", "eth0")
        self.host.assert_not_called()
        self.assertEqual(self.st.flow_resets, {})
        self.assertEqual(len(result["warnings"]), 1)
        self.assertIn("keep their old route until they close", result["warnings"][0])
        self.assertTrue(result["warnings"][0].endswith("eth0"))

    def test_a_failed_reset_is_a_warning_not_a_failed_move(self):
        self.host.side_effect = InterMuxError("nft is not installed")
        result = self.move("wlan0", "eth0")
        self.assertEqual(self.st.adoptions[0].iface, "eth0")
        self.assertEqual(len(result["warnings"]), 1)
        self.assertIn("could not be reset", result["warnings"][0])

    def test_remove_route_resets_after_the_release(self):
        self.st.saved_routes = [state.SavedRoute(1000, "wlan0", APP)]
        with mock.patch.object(engine.procs, "list_procs", return_value=[mock.Mock(pid=5, uid=1000), mock.Mock(pid=6, uid=1000)]):
            self.host.reset_mock()
            engine.remove_route("wlan0", APP, user=USER)
        self.host.assert_called_once_with([5, 6])               # the members found before the release

    def test_remove_route_with_the_setting_off(self):
        self.off()
        engine.remove_route("wlan0", APP, user=USER)
        self.host.assert_not_called()

    def test_the_watcher_resets_on_retarget_pause_and_removal(self):
        self.st.adoptions = [adoption(network="office")]
        gone = {}

        def run_pass(links, now):
            return engine.restore_pass(gone=gone, now=now, links=links, current={}, )

        office_elsewhere = {"usb0": Link("usb0", True, "office")}
        run_pass(office_elsewhere, 100.0)
        self.assertEqual(run_pass(office_elsewhere, 102.0), {"restored": ["firefox"]})          # retarget
        self.assertEqual(self.host.call_count, 1)
        gone.clear()
        run_pass({}, 104.0)
        self.assertEqual(run_pass({}, 106.0), {"paused": ["firefox"]})                          # wait
        self.assertEqual(self.host.call_count, 2)

    def test_the_watcher_resets_when_a_route_is_removed(self):
        self.st.adoptions = [adoption(network="office", restore=False)]
        self.st.saved_routes = [state.SavedRoute(1000, "wlan0", APP, False, "office")]
        gone = {}
        engine.restore_pass(gone=gone, now=100.0, links={}, current={})
        report = engine.restore_pass(gone=gone, now=102.0, links={}, current={})
        self.assertEqual(report, {"removed": ["firefox"]})
        self.host.assert_called_once_with([5, 6])

    def test_the_watcher_leaves_connections_alone_when_nothing_changes(self):
        self.st.adoptions = [adoption(network="office")]
        engine.restore_pass(gone={}, now=100.0, links={"wlan0": Link("wlan0", True, "office")}, current={})
        self.host.assert_not_called()


class NamespaceMoveTests(EngineBase):
    def setUp(self):
        super().setUp()
        self.st.bindings = [binding()]

    def test_a_live_move_resets_the_namespace(self):
        result = self.move("wlan0", "eth0")
        self.ns.assert_called_once_with(NS)
        self.assertEqual(result["warnings"], [])
        self.assertIn("ns:" + NS, self.st.flow_resets)
        self.host.assert_not_called()

    def test_with_the_setting_off(self):
        self.off()
        result = self.move("wlan0", "eth0")
        self.ns.assert_not_called()
        self.assertEqual(len(result["warnings"]), 1)
        self.assertIn("keep their old route until they close", result["warnings"][0])

    def test_removing_the_route_resets_the_namespace(self):
        engine.remove_route("wlan0", APP, user=USER)
        self.ns.assert_called_once_with(NS)

    def test_restoring_a_removed_route_resets_it_again(self):
        self.st.bindings = [binding(released=True)]
        engine.restore_route("wlan0", APP, user=USER)
        self.ns.assert_called_once_with(NS)

    def test_the_watcher_resets_on_retarget_and_wait_and_removal(self):
        self.st.bindings = [binding(moved_to="eth0", network="office")]
        self.st.egress = {"wlan0": "eth0"}
        gone = {}
        elsewhere = {"usb0": Link("usb0", True, "office")}
        engine.restore_pass(gone=gone, now=100.0, links=elsewhere, current={})
        self.assertEqual(engine.restore_pass(gone=gone, now=102.0, links=elsewhere, current={}), {"restored": ["firefox"]})
        self.assertEqual(self.ns.call_count, 1)
        gone.clear()
        engine.restore_pass(gone=gone, now=104.0, links={}, current={})
        self.assertEqual(engine.restore_pass(gone=gone, now=106.0, links={}, current={}), {"paused": ["firefox"]})
        self.assertEqual(self.ns.call_count, 2)
        self.st.bindings[0].restore = False
        gone.clear()
        engine.restore_pass(gone=gone, now=200.0, links={}, current={})
        self.assertEqual(engine.restore_pass(gone=gone, now=202.0, links={}, current={}), {"removed": ["firefox"]})
        self.assertEqual(self.ns.call_count, 3)

    def test_the_watcher_stays_quiet_with_the_setting_off(self):
        self.off()
        self.st.bindings = [binding(moved_to="eth0", network="office")]
        self.st.egress = {"wlan0": "eth0"}
        engine.restore_pass(gone={}, now=100.0, links={}, current={})
        engine.restore_pass(gone={}, now=102.0, links={}, current={})
        self.ns.assert_not_called()


class ExpiryTests(EngineBase):
    def test_a_finished_window_is_deleted_and_forgotten(self):
        self.st.flow_resets = {"host": 100.0, "ns:" + NS: 100.0, "ns:ns_00000002": 5000.0}
        with mock.patch.object(engine.netns, "namespace_exists", return_value=True):
            self.assertTrue(engine._expire_flow_resets(self.st, now=200.0))
        self.assertEqual(self.drop.call_args_list, [mock.call(None), mock.call(NS)])
        self.assertEqual(self.st.flow_resets, {"ns:ns_00000002": 5000.0})

    def test_a_window_still_running_is_kept(self):
        self.st.flow_resets = {"host": 300.0}
        self.assertFalse(engine._expire_flow_resets(self.st, now=200.0))
        self.drop.assert_not_called()

    def test_a_gone_namespace_is_just_forgotten(self):
        self.st.flow_resets = {"ns:" + NS: 100.0}
        with mock.patch.object(engine.netns, "namespace_exists", return_value=False):
            engine._expire_flow_resets(self.st, now=200.0)
        self.drop.assert_not_called()
        self.assertEqual(self.st.flow_resets, {})


class AdoptTests(unittest.TestCase):
    """adopt() of a running app resets what the app had open (decision: a running app is routed too)."""

    def run_adopt(self, setting):
        st = state.State(user_settings={"1000": {"reconnect_on_move": setting}} if setting is not None else {})
        host = mock.Mock(return_value=flows.ResetResult(flows=2))
        proc = mock.Mock(pid=10, uid=1000)
        patches = [
            mock.patch.object(engine, "_find_interface", return_value=mock.Mock(bindable=True, gateways=["10.0.0.1"])),
            mock.patch.object(engine.state, "load_state", return_value=st),
            mock.patch.object(engine.state, "save_state"),
            mock.patch.object(engine.apps, "get_handler", return_value=mock.Mock(comm_names=lambda a: [])),
            mock.patch.object(engine.procs, "find_app_procs", return_value=[proc]),
            mock.patch.object(engine.procs, "list_procs", return_value=[proc]),
            mock.patch.object(engine.procs, "descendants", return_value=[10]),
            mock.patch.object(engine.procs, "start_time", return_value=1),
            mock.patch.object(engine, "filter_host_netns", return_value=[10]),
            mock.patch.object(engine, "_real_uid", return_value=1000),
            mock.patch.object(engine.adopt_sys, "pid_group", return_value=None),
            mock.patch.object(engine.adopt_sys, "pick_slot", return_value=1),
            mock.patch.object(engine.adopt_sys, "kernel_slots", return_value=set()),
            mock.patch.object(engine.adopt_sys, "read_cgroup_path", return_value=None),
            mock.patch.object(engine.adopt_sys, "ensure_group"),
            mock.patch.object(engine.adopt_sys, "move_pids", return_value=[10]),
            mock.patch.object(engine.adopt_sys, "apply_policy", return_value=[]),
            mock.patch.object(engine.adopt_sys, "apply_nft"),
            mock.patch.object(engine.flows, "reset_host_flows", host),
        ]
        for p in patches:
            p.start()
        try:
            return engine.adopt("eth0", APP, user=USER), host, st
        finally:
            mock.patch.stopall()

    def test_on_resets_and_drops_the_old_warning(self):
        result, host, st = self.run_adopt(None)
        host.assert_called_once_with([10])
        self.assertEqual(result["warnings"], ["DNS lookups use the system's normal route"])
        self.assertIn("host", st.flow_resets)

    def test_off_keeps_the_short_warning(self):
        result, host, st = self.run_adopt(False)
        host.assert_not_called()
        self.assertIn("keep their old route until they reconnect", result["warnings"][0])

    def test_the_bridge_can_carry_the_setting_with_the_route(self):
        _result, host, st = self.run_adopt(None)
        with mock.patch.object(engine.state, "load_state", return_value=st):
            engine._remember_route(st, 1000, "eth0", APP, True, None, None, False)
        self.assertFalse(st.setting(1000, "reconnect_on_move"))


if __name__ == "__main__":
    unittest.main()
