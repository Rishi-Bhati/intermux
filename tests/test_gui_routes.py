"""Saved routes in the bridge: validation of the new operations, snapshot composition, notices, and what each
operation sends to the helper."""
from __future__ import annotations

import tempfile
import threading
import unittest
from pathlib import Path
from unittest import mock

from intermux import gui_bridge, routes, state
from intermux.errors import HelperError, InterMuxError, ValidationError
from intermux.system.netinfo import Address, Interface

APP = "/usr/bin/firefox"


def parse(op, args):
    return gui_bridge._parse_request({"v": 1, "id": 1, "op": op, "args": args})[2]


def iface(name, kind="wifi", up=True, default=True):
    return Interface(name, kind, up, "UP" if up else "DOWN", ["UP"] if up else [], None, 1500,
                     [Address("inet", "192.168.1.4", 24, None, "global")] if up else [], default and up,
                     ["192.168.1.1"] if default and up else [])


class ValidationTests(unittest.TestCase):
    def test_every_new_operation_checks_its_arguments(self):
        good = {"iface": "wlan0", "app": APP}
        for op in ("remove_route", "restore_route", "forget_route", "start_app"):
            with self.subTest(op=op):
                self.assertEqual(parse(op, good), good)
                for bad in ({}, {"iface": "wlan0"}, {"iface": "x" * 20, "app": APP}, {"iface": "wlan0", "app": "rel"},
                            {"iface": "wlan0", "app": APP, "extra": 1}):
                    with self.assertRaises(ValidationError):
                        parse(op, bad)
        self.assertEqual(parse("restore_now", {"iface": "wlan0"}), {"iface": "wlan0"})
        with self.assertRaises(ValidationError):
            parse("restore_now", {"iface": "wlan0", "app": APP})
        with self.assertRaises(ValidationError):
            parse("restore_now", {})

    def test_settings_take_only_the_two_booleans(self):
        self.assertEqual(parse("set_settings", {"auto_restore": False}), {"auto_restore": False})
        self.assertEqual(parse("set_settings", {}), {})
        for bad in ({"auto_restore": "no"}, {"route_on_start": 1}, {"other": True}):
            with self.assertRaises(ValidationError):
                parse("set_settings", bad)

    def test_route_options(self):
        ok = {"iface": "wlan0", "app": APP, "restore": False, "running_choice": "adopt", "network": None}
        self.assertEqual(parse("set_route_options", ok), ok)
        self.assertEqual(parse("set_route_options", {"iface": "wlan0", "app": APP, "network": "mist"})["network"], "mist")
        for bad in ({"iface": "wlan0"}, {"iface": "wlan0", "app": APP, "restore": "yes"},
                    {"iface": "wlan0", "app": APP, "running_choice": "never"},
                    {"iface": "wlan0", "app": APP, "network": 5}, {"iface": "wlan0", "app": APP, "network": "a\nb"},
                    {"iface": "wlan0", "app": APP, "dns": "x"}):
            with self.subTest(bad=bad), self.assertRaises(ValidationError):
                parse("set_route_options", bad)

    def test_bind_and_batch_accept_adopt_and_restore_but_not_bridge_fields(self):
        args = parse("batch", {"ops": [{"op": "bind", "iface": "wlan0", "app": APP, "running_policy": "adopt", "restore": False}]})
        self.assertEqual((args["ops"][0]["running_policy"], args["ops"][0]["restore"]), ("adopt", False))
        self.assertNotIn("implicit_policy", args["ops"][0])
        implicit = parse("batch", {"ops": [{"op": "bind", "iface": "wlan0", "app": APP}]})["ops"][0]
        self.assertTrue(implicit["implicit_policy"] and implicit["implicit_restore"])
        for key, value in (("network", "mist"), ("auto_restore", True), ("env", {})):
            with self.subTest(key=key), self.assertRaisesRegex(ValidationError, "bridge supplies"):
                parse("batch", {"ops": [{"op": "bind", "iface": "wlan0", "app": APP, key: value}]})
        with self.assertRaises(ValidationError):
            parse("batch", {"ops": [{"op": "bind", "iface": "wlan0", "app": APP, "restore": "yes"}]})
        with self.assertRaises(ValidationError):
            parse("batch", {"ops": [{"op": "adopt", "iface": "wlan0", "app": APP, "running_policy": "adopt"}]})
        self.assertEqual(parse("bind", {"iface": "wlan0", "app": APP})["ops"][0]["op"], "bind")

    def test_move_app_policy(self):
        args = parse("move_app", {"iface": "wlan0", "app": APP, "to": "eth0"})
        self.assertEqual((args["running_policy"], args["implicit_policy"]), ("close", True))
        args = parse("move_app", {"iface": "wlan0", "app": APP, "to": "eth0", "running_policy": "adopt"})
        self.assertEqual((args["running_policy"], "implicit_policy" in args), ("adopt", False))
        for bad in ({"running_policy": "separate"}, {"running_policy": "ask"}, {"restore": True}, {"network": "x"}):
            with self.subTest(bad=bad), self.assertRaises(ValidationError):
                parse("move_app", {"iface": "wlan0", "app": APP, "to": "eth0", **bad})


class SnapshotCompositionTests(unittest.TestCase):
    def test_lane_order_keeps_a_missing_lane_in_place(self):
        interfaces = {"enp3s0": iface("enp3s0", "ethernet"), "wlan0": iface("wlan0"), "wlan1": iface("wlan1", up=False)}
        lanes = {"wlp9s0": routes.Lane("wifi", "mist", "mist"), "usb9": routes.Lane("usb", None, "usb9")}
        names = gui_bridge.lane_names(interfaces, ["wlan0", "usb9", "wlp9s0", "wlan1"], lanes)
        # routable links by kind (ethernet, wifi, usb) with the missing ones sorted as if they were up; the down
        # adapter that has a route is last among them.
        self.assertEqual(names, ["enp3s0", "wlan0", "wlp9s0", "usb9", "wlan1"])

    def test_a_remembered_name_without_a_kind_still_has_a_lane(self):
        self.assertEqual(gui_bridge.lane_names({}, ["gone0"], {}), ["gone0"])

    def test_status_words(self):
        status = gui_bridge.route_status
        base = dict(running=True, available=True, paused=False, starting=False, error=None)
        self.assertEqual(status(**base), "routed")
        self.assertEqual(status(**{**base, "available": False}), "waiting")
        self.assertEqual(status(**{**base, "paused": True}), "waiting")
        self.assertEqual(status(**{**base, "running": False}), "not_running")
        self.assertEqual(status(**{**base, "running": False, "error": "boom"}), "failed")
        self.assertEqual(status(**{**base, "running": False, "starting": True}), "starting")
        self.assertEqual(status(**{**base, "error": "stale"}), "routed")

    def test_saved_routes_without_a_running_app_become_not_running_rows(self):
        data = routes.Data()
        routes.save_route(data, routes.Route(APP, "Firefox", "wlan0", network="mist", running_choice="adopt"))
        routes.save_route(data, routes.Route("/usr/bin/vlc", "VLC", "wlan0", error="exited at once"))
        live = [{"iface": "wlan0", "app": "/usr/bin/gimp", "name": "gimp", "kind": "bound", "id": None,
                 "running": True, "pids": [5], "log_path": None, "restore": True, "network": None, "paused": False},
                {"iface": "wlan0", "app": "/usr/bin/vlc", "name": "VLC", "kind": "bound", "id": None,
                 "running": False, "pids": [], "log_path": None, "restore": True, "network": None, "paused": False}]
        rows = gui_bridge.merge_bindings(live, data, lambda i, n: True, set())
        by_app = {row["app"]: row for row in rows}
        self.assertEqual(by_app["/usr/bin/gimp"]["status"], "routed")
        self.assertFalse(by_app["/usr/bin/gimp"]["saved"])
        self.assertEqual((by_app[APP]["status"], by_app[APP]["saved"], by_app[APP]["running_choice"], by_app[APP]["network"]),
                         ("not_running", True, "adopt", "mist"))
        self.assertEqual((by_app["/usr/bin/vlc"]["status"], by_app["/usr/bin/vlc"]["error"]), ("failed", "exited at once"))
        self.assertEqual(len(rows), 3)
        for row in rows:
            for key in ("iface", "app", "name", "kind", "id", "running", "pids", "log_path", "status", "restore",
                        "network", "running_choice", "error", "saved"):
                self.assertIn(key, row)
            self.assertNotIn("paused", row)

    def test_a_live_route_on_a_network_that_is_away_is_waiting(self):
        data = routes.Data()
        routes.save_route(data, routes.Route(APP, "Firefox", "wlan0", network="mist"))
        live = [{"iface": "wlan0", "app": APP, "name": "Firefox", "kind": "shifted", "id": "ab", "running": True,
                 "pids": [4], "log_path": None, "restore": True, "network": "mist", "paused": False}]
        rows = gui_bridge.merge_bindings(live, data, lambda i, n: False, set())
        self.assertEqual(rows[0]["status"], "waiting")
        rows = gui_bridge.merge_bindings(live, data, lambda i, n: True, {("wlan0", APP)})
        self.assertEqual(rows[0]["status"], "starting")

    def test_full_snapshot_for_a_missing_and_a_waiting_lane(self):
        with tempfile.TemporaryDirectory() as d:
            gui_bridge.use_store(routes.Store(Path(d, "r.json"), history_path=Path(d, "x")))
            self.addCleanup(gui_bridge.use_store, None)

            def fill(data):
                routes.save_route(data, routes.Route(APP, "Firefox", "wlp9s0", network="mist"))
                routes.remember_lane(data, "wlp9s0", "wifi", "mist", "mist")
                routes.save_route(data, routes.Route("/usr/bin/vlc", "VLC", "wlan1", network="cafe"))
                routes.remember_lane(data, "wlan1", "wifi", "cafe", "cafe")
            gui_bridge.store().edit(fill)
            interfaces = [iface("wlan0"), iface("wlan1")]
            service = gui_bridge._Service(lambda _: None, threading.Event())
            with mock.patch.object(gui_bridge.os, "getuid", return_value=1000), \
                 mock.patch.object(gui_bridge.netinfo, "list_interfaces", return_value=interfaces), \
                 mock.patch.object(gui_bridge.wifi, "ssids", return_value={"wlan0": "home", "wlan1": "other"}), \
                 mock.patch.object(gui_bridge.state, "load_state", return_value=state.State()), \
                 mock.patch.object(gui_bridge.procs, "list_procs", return_value=[]), \
                 mock.patch.object(gui_bridge.traffic, "read_counters", return_value={}), \
                 mock.patch.object(gui_bridge.deps, "missing_required", return_value=[]):
                snap = service.snapshot(force=True)
            lanes = {row["name"]: row for row in snap["interfaces"]}
            self.assertEqual(list(lanes), ["wlan0", "wlan1", "wlp9s0"])     # the missing one sorts as if it were up
            self.assertEqual((lanes["wlan0"]["title"], lanes["wlan0"]["ssid"], lanes["wlan0"]["state"]), ("home", "home", "up"))
            self.assertEqual((lanes["wlp9s0"]["title"], lanes["wlp9s0"]["ssid"], lanes["wlp9s0"]["state"], lanes["wlp9s0"]["kind"]),
                             ("mist", "mist", "missing", "wifi"))
            self.assertTrue(lanes["wlp9s0"]["waiting"])
            self.assertTrue(lanes["wlan1"]["waiting"])         # the adapter is up, but on another network
            self.assertFalse(lanes["wlan0"]["waiting"])
            self.assertFalse(lanes["wlp9s0"]["can_set_dns"])
            statuses = {row["app"]: row["status"] for row in snap["bindings"]}
            self.assertEqual(statuses, {APP: "not_running", "/usr/bin/vlc": "not_running"})
            self.assertEqual(snap["settings"], {"auto_restore": True, "route_on_start": False, "reconnect_on_move": True})
            self.assertEqual((snap["recently_removed"], snap["notices"]), ([], []))


class NoticeTests(unittest.TestCase):
    @staticmethod
    def event(ident, kind, at="2026-12-06T10:00:00+00:00", **kw):
        return state.Event(**{**dict(id=ident, uid=1000, kind=kind, iface="wlan0", app=APP, name="Firefox",
                                     network="mist", at=at), **kw})

    def data(self):
        data = routes.Data(last_root_event=3)
        routes.save_route(data, routes.Route(APP, "Firefox", "wlan0", network="mist", saved_at=1))
        return data

    def test_texts_match_the_spec(self):
        data = self.data()
        gui_bridge.apply_root_events(data, [self.event(4, "paused"), self.event(5, "restored")], 1000)
        self.assertEqual([n.text for n in data.notices], ["mist is gone. Firefox paused until it returns.",
                                                          "mist is back. Firefox is routed through it again."])
        self.assertEqual([n.id for n in data.notices], [1, 2])
        self.assertEqual(data.last_root_event, 5)

    def test_a_removed_route_moves_to_recently_removed_with_an_undo(self):
        data = self.data()
        gui_bridge.apply_root_events(data, [self.event(4, "removed")], 1000)
        self.assertEqual(data.routes, [])
        self.assertEqual([r.route.app for r in data.removed], [APP])
        self.assertEqual(data.notices[0].text, "mist is gone. Firefox now uses the default network.")
        self.assertEqual(data.notices[0].undo, {"op": "restore_route", "args": {"iface": "wlan0", "app": APP}})

    def test_each_event_is_used_once_and_other_users_are_ignored(self):
        data = self.data()
        events = [self.event(4, "paused"), self.event(5, "paused", uid=2000)]
        self.assertTrue(gui_bridge.apply_root_events(data, events, 1000))
        self.assertFalse(gui_bridge.apply_root_events(data, events, 1000))
        self.assertEqual(len(data.notices), 1)

    def test_events_older_than_the_saved_route_are_not_about_it(self):
        data = self.data()
        data.routes[0].saved_at = 2_000_000_000
        gui_bridge.apply_root_events(data, [self.event(4, "removed")], 1000)
        self.assertEqual((len(data.routes), data.notices, data.last_root_event), (1, [], 4))

    def test_a_fresh_file_does_not_announce_history(self):
        data = routes.Data()
        gui_bridge.apply_root_events(data, [self.event(7, "paused"), self.event(8, "restored")], 1000)
        self.assertEqual((data.notices, data.last_root_event), ([], 8))

    def test_the_lane_title_falls_back_to_the_saved_lane_then_the_adapter(self):
        data = self.data()
        data.lanes["wlan0"] = routes.Lane("wifi", "mist", "mist")
        gui_bridge.apply_root_events(data, [self.event(4, "restored", network=None)], 1000)
        gui_bridge.apply_root_events(data, [self.event(5, "restored", network=None, iface="eth9", app="/usr/bin/x", name="x")], 1000)
        self.assertEqual([n.text for n in data.notices],
                         ["mist is back. Firefox is routed through it again.", "eth9 is back. x is routed through it again."])


class OperationTests(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        gui_bridge.use_store(routes.Store(Path(self.dir.name, "r.json"), history_path=Path(self.dir.name, "x")))
        self.addCleanup(gui_bridge.use_store, None)
        self.service = gui_bridge._Service(lambda _: None, threading.Event())
        self.calls = []
        patches = [
            mock.patch.object(gui_bridge.helper_client, "call", side_effect=self.fake_call),
            mock.patch.object(gui_bridge.helper_client, "batch", side_effect=self.fake_batch),
            mock.patch.object(gui_bridge.wifi, "ssids", return_value={"wlan0": "mist"}),
            mock.patch.object(gui_bridge, "_env", return_value={}),
            mock.patch.object(gui_bridge.state, "load_state", return_value=state.State()),
            mock.patch.object(gui_bridge.procs, "list_procs", return_value=[]),
            mock.patch.object(gui_bridge.os, "getuid", return_value=1000),
            mock.patch.object(gui_bridge.netinfo, "list_interfaces", return_value=[iface("wlan0")]),
            mock.patch.object(gui_bridge.desktop_entries, "scan_desktop_entries", return_value=[]),
        ]
        for patch in patches:
            patch.start()
            self.addCleanup(patch.stop)
        self.batch_results = None
        self.call_error = {}
        self.live = []

    def fake_call(self, action, params=None, **_):
        self.calls.append((action, params))
        if action in self.call_error:
            raise self.call_error[action]
        return {"restored": ["Firefox"]} if action == "restore_now" else {}

    def fake_batch(self, ops, **_):
        self.calls.append(("batch", ops))
        return self.batch_results or [{"ok": True, "data": {"pid": 77}} for _ in ops]

    def saved(self, **kw):
        route = routes.Route(APP, "Firefox", "wlan0", network="mist", **kw)
        gui_bridge.store().edit(lambda d: routes.save_route(d, route))
        return route

    def read(self):
        return gui_bridge.store().read()

    def test_a_route_is_saved_with_its_network_and_the_bridge_fills_in_what_it_owns(self):
        self.service.run("batch", {"ops": [{"op": "bind", "iface": "wlan0", "app": APP, "dns": ["1.1.1.1"],
                                            "running_policy": "ask", "restore": True}]})
        sent = self.calls[0][1][0]
        self.assertEqual((sent["network"], sent["auto_restore"], sent["env"]), ("mist", True, {}))
        self.assertNotIn("implicit_policy", sent)
        route = routes.find(self.read(), "wlan0", APP)
        self.assertEqual((route.network, route.dns, route.restore, route.error), ("mist", "1.1.1.1", True, None))
        self.assertEqual(self.read().recent[0].app, APP)

    def test_a_remembered_running_choice_is_used_when_the_window_names_none(self):
        self.saved(running_choice="adopt", restore=False)
        self.service.run("batch", {"ops": [{"op": "bind", "iface": "wlan0", "app": APP, "dns": "keep"}]} if False else
                         gui_bridge._validate_args("batch", {"ops": [{"op": "bind", "iface": "wlan0", "app": APP}]}))
        sent = self.calls[0][1][0]
        self.assertEqual((sent["op"], sent["restore"]), ("adopt", False))
        self.assertNotIn("dns", sent)
        self.assertNotIn("env", sent)

    def test_an_explicit_policy_beats_the_remembered_one(self):
        self.saved(running_choice="adopt")
        self.service.run("batch", gui_bridge._validate_args("batch", {"ops": [
            {"op": "bind", "iface": "wlan0", "app": APP, "running_policy": "close"}]}))
        self.assertEqual((self.calls[0][1][0]["op"], self.calls[0][1][0]["running_policy"]), ("bind", "close"))

    def test_a_running_policy_of_adopt_is_sent_as_adopt(self):
        self.service.run("batch", gui_bridge._validate_args("batch", {"ops": [
            {"op": "bind", "iface": "wlan0", "app": APP, "running_policy": "adopt", "dns": ["1.1.1.1"]}]}))
        sent = self.calls[0][1][0]
        self.assertEqual((sent["op"], sorted(sent)), ("adopt", ["app", "auto_restore", "iface", "network", "op", "reconnect_on_move", "restore"]))

    def test_a_failed_bind_leaves_an_error_on_the_row_but_a_question_does_not(self):
        self.batch_results = [{"ok": False, "error": {"code": "launch_failed", "message": "exited at once"}}]
        self.service.run("batch", gui_bridge._validate_args("batch", {"ops": [{"op": "bind", "iface": "wlan0", "app": APP}]}))
        self.assertEqual(routes.find(self.read(), "wlan0", APP).error, "exited at once")
        self.batch_results = [{"ok": False, "error": {"code": "already_running", "message": "running"}}]
        self.service.run("batch", gui_bridge._validate_args("batch", {"ops": [{"op": "bind", "iface": "wlan0", "app": "/usr/bin/vlc"}]}))
        self.assertIsNone(routes.find(self.read(), "wlan0", "/usr/bin/vlc"))

    def test_remove_route_goes_to_recently_removed_and_offers_undo(self):
        self.saved()
        reply = self.service.run("remove_route", {"iface": "wlan0", "app": APP})
        self.assertEqual(reply, {"undo": {"op": "restore_route", "args": {"iface": "wlan0", "app": APP}}})
        data = self.read()
        self.assertEqual((data.routes, [r.route.app for r in data.removed]), ([], [APP]))
        self.assertEqual(self.calls, [])        # nothing running: root has nothing to do

    def test_remove_route_of_a_live_route_calls_the_helper_first(self):
        self.saved()
        row = {"iface": "wlan0", "app": APP, "name": "Firefox", "kind": "shifted", "id": "ab", "running": True,
               "pids": [3], "log_path": None, "restore": True, "network": "mist", "paused": False}
        with mock.patch.object(gui_bridge, "_bindings", return_value=[row]):
            self.service.run("remove_route", {"iface": "wlan0", "app": APP})
        self.assertEqual(self.calls, [("remove_route", {"iface": "wlan0", "app": APP})])

    def test_a_helper_refusal_keeps_the_saved_route(self):
        self.saved()
        row = {"iface": "wlan0", "app": APP, "name": "Firefox", "kind": "bound", "id": None, "running": True,
               "pids": [3], "log_path": None}
        self.call_error["remove_route"] = HelperError("shares this network", code="shared_route")
        with mock.patch.object(gui_bridge, "_bindings", return_value=[row]), self.assertRaises(HelperError):
            self.service.run("remove_route", {"iface": "wlan0", "app": APP})
        self.assertEqual(len(self.read().routes), 1)

    def test_a_live_route_made_outside_the_window_can_still_be_removed_and_undone(self):
        row = {"iface": "wlan0", "app": APP, "name": "Firefox", "kind": "bound", "id": None, "running": True,
               "pids": [3], "log_path": None, "restore": False, "network": "mist"}
        with mock.patch.object(gui_bridge, "_bindings", return_value=[row]):
            self.service.run("remove_route", {"iface": "wlan0", "app": APP})
        removed = self.read().removed
        self.assertEqual((removed[0].route.app, removed[0].route.restore), (APP, False))

    def test_restore_route_saves_it_again_and_asks_root_to_put_it_back(self):
        self.saved()
        self.service.run("remove_route", {"iface": "wlan0", "app": APP})
        self.service.run("restore_route", {"iface": "wlan0", "app": APP})
        self.assertEqual([c[0] for c in self.calls], ["restore_route"])
        self.assertEqual((len(self.read().routes), self.read().removed), (1, []))

    def test_restore_route_of_an_app_that_is_not_running_just_brings_the_row_back(self):
        self.saved()
        self.service.run("remove_route", {"iface": "wlan0", "app": APP})
        self.call_error["restore_route"] = HelperError("not running", code="not_running")
        self.assertEqual(self.service.run("restore_route", {"iface": "wlan0", "app": APP}), {})
        self.assertEqual(len(self.read().routes), 1)

    def test_restore_route_on_a_lane_that_is_away_waits_without_an_error(self):
        self.saved()
        self.service.run("remove_route", {"iface": "wlan0", "app": APP})
        with mock.patch.object(gui_bridge.wifi, "ssids", return_value={"wlan0": "other"}):
            self.assertEqual(self.service.run("restore_route", {"iface": "wlan0", "app": APP}), {})
        self.assertEqual(self.calls, [])
        self.assertEqual(len(self.read().routes), 1)

    def test_restore_route_of_an_unknown_route_is_not_saved(self):
        with self.assertRaises(InterMuxError) as caught:
            self.service.run("restore_route", {"iface": "wlan0", "app": APP})
        self.assertEqual(caught.exception.code, "not_saved")

    def test_forget_route_deletes_the_saved_route_and_the_removed_entry(self):
        self.saved()
        self.service.run("remove_route", {"iface": "wlan0", "app": APP})
        self.saved()
        self.service.run("forget_route", {"iface": "wlan0", "app": APP})
        data = self.read()
        self.assertEqual((data.routes, data.removed), ([], []))

    def test_start_app_binds_through_the_saved_route(self):
        self.saved(dns="1.1.1.1, 9.9.9.9", limit={"down": 5.0, "up": None}, restore=False)
        reply = self.service.run("start_app", {"iface": "wlan0", "app": APP})
        self.assertEqual(reply, {"pid": 77})
        sent = self.calls[0][1][0]
        self.assertEqual((sent["dns"], sent["limit"], sent["restore"], sent["running_policy"]),
                         (["1.1.1.1", "9.9.9.9"], {"down": 5.0, "up": None}, False, "ask"))

    def test_start_app_errors(self):
        with self.assertRaises(InterMuxError) as caught:
            self.service.run("start_app", {"iface": "wlan0", "app": APP})
        self.assertEqual(caught.exception.code, "not_saved")
        self.saved()
        with mock.patch.object(gui_bridge.wifi, "ssids", return_value={"wlan0": "other"}), \
                self.assertRaises(InterMuxError) as caught:
            self.service.run("start_app", {"iface": "wlan0", "app": APP})
        self.assertEqual((caught.exception.code, caught.exception.message), ("network_missing", "mist is not connected"))
        self.batch_results = [{"ok": False, "error": {"code": "launch_failed", "message": "bad"}}]
        with self.assertRaises(InterMuxError) as caught:
            self.service.run("start_app", {"iface": "wlan0", "app": APP})
        self.assertEqual(caught.exception.code, "launch_failed")
        self.assertEqual(routes.find(self.read(), "wlan0", APP).error, "bad")

    def test_a_started_route_clears_its_old_error(self):
        route = self.saved()
        route.error = "old"
        gui_bridge.store().edit(lambda d: routes.save_route(d, route))
        self.service.run("start_app", {"iface": "wlan0", "app": APP})
        self.assertIsNone(routes.find(self.read(), "wlan0", APP).error)

    def test_settings_are_saved_and_synced_only_when_root_has_something_to_hold(self):
        reply = self.service.run("set_settings", {"auto_restore": False})
        self.assertEqual((reply["settings"], reply["synced"]), ({"auto_restore": False, "route_on_start": False, "reconnect_on_move": True}, False))
        self.assertEqual(self.calls, [])
        reply = self.service.run("set_settings", {"route_on_start": True})
        self.assertTrue(reply["synced"])
        self.assertEqual(self.calls[0][0], "set_route_options")
        self.assertEqual((self.calls[0][1]["auto_restore"], self.calls[0][1]["route_on_start"]), (False, True))

    def test_route_options_sync_the_flags_to_root(self):
        self.saved()
        self.service.run("set_settings", {"route_on_start": True})
        self.calls.clear()
        self.service.run("set_route_options", {"iface": "wlan0", "app": APP, "restore": False})
        self.assertEqual(self.calls[0][1]["routes"], [{"iface": "wlan0", "app": APP, "restore": False, "network": "mist"}])
        self.calls.clear()
        self.service.run("set_route_options", {"iface": "wlan0", "app": APP, "running_choice": "close"})
        self.assertEqual(self.calls, [])
        self.assertEqual(routes.find(self.read(), "wlan0", APP).running_choice, "close")
        with self.assertRaises(InterMuxError) as caught:
            self.service.run("set_route_options", {"iface": "wlan0", "app": "/usr/bin/none", "restore": False})
        self.assertEqual(caught.exception.code, "not_saved")

    def test_a_cancelled_password_prompt_does_not_lose_the_setting(self):
        self.call_error["set_route_options"] = HelperError("cancelled", code="permission_denied")
        reply = self.service.run("set_settings", {"route_on_start": True})
        self.assertEqual((reply["settings"]["route_on_start"], reply["synced"]), (True, False))
        self.assertTrue(self.read().settings["route_on_start"])

    def test_restore_now_returns_the_names(self):
        self.assertEqual(self.service.run("restore_now", {"iface": "wlan0"}), {"restored": ["Firefox"]})

    def test_move_app_uses_the_remembered_choice_and_moves_the_saved_route(self):
        self.saved(running_choice="adopt")
        with mock.patch.object(gui_bridge.wifi, "ssids", return_value={"eth0": None}):
            self.service.run("move_app", gui_bridge._validate_args("move_app", {"iface": "wlan0", "app": APP, "to": "eth0"}))
        action, params = self.calls[0]
        self.assertEqual((action, params["running_policy"], params["to"], params["restore"]), ("move_app", "adopt", "eth0", True))
        self.assertNotIn("implicit_policy", params)
        self.assertEqual([(r.iface, r.network) for r in self.read().routes], [("eth0", None)])

    def test_move_app_close_is_the_default_and_an_explicit_choice_wins(self):
        self.saved(running_choice="adopt")
        self.service.run("move_app", gui_bridge._validate_args(
            "move_app", {"iface": "wlan0", "app": APP, "to": "eth0", "running_policy": "close"}))
        self.assertEqual(self.calls[0][1]["running_policy"], "close")

    def test_a_failed_move_leaves_the_saved_route_where_it_was(self):
        self.saved()
        self.call_error["move_app"] = HelperError("cannot move", code="needs_restart")
        with self.assertRaises(HelperError):
            self.service.run("move_app", gui_bridge._validate_args("move_app", {"iface": "wlan0", "app": APP, "to": "eth0",
                                                                                "running_policy": "adopt"}))
        self.assertEqual([r.iface for r in self.read().routes], ["wlan0"])


if __name__ == "__main__":
    unittest.main()
