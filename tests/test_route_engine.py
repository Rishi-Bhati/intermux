"""Root side of saved routes: state fields, helper validation, remove/restore, the restore pass and route_on_start.
System calls are replaced; the decisions come from intermux.restore (tested on its own)."""
from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from intermux import engine, restore, state, watch
from intermux.errors import ConflictError, NotFoundError, ValidationError
from intermux.helper import protocol, server
from intermux.restore import Link
from intermux.system.session import UserInfo

USER = UserInfo(uid=1000, gid=1000, username="u", home="/home/u")
APP = "/usr/bin/firefox"


def binding(iface="wlan0", app=APP, **kw):
    return state.Binding(iface=iface, app=app, app_name="firefox", namespace="ns_00000001", subnet="10.200.1.0/24",
                         table=1001, priority=1001, uid=kw.pop("uid", 1000), **kw)


def adoption(iface="wlan0", app=APP, **kw):
    return state.Adoption(id="0123456789abcdef", iface=iface, app=app, app_name="firefox", slot=1,
                          group="intermux/adopt-0123456789abcdef", mark=257, table=2001, priority=2001,
                          uid=kw.pop("uid", 1000), pids=[5], **kw)


class StateFieldTests(unittest.TestCase):
    def test_new_fields_round_trip_and_old_files_get_defaults(self):
        st = state.State(
            bindings=[binding(restore=False, network="mist", released=True)],
            adoptions=[adoption(restore=False, network="mist", paused=True, egress="wlan1")],
            subnets={"wlan0": "10.200.1.0/24"}, egress={"wlan0": "*default"},
            user_settings={"1000": {"auto_restore": False, "route_on_start": True}},
            saved_routes=[state.SavedRoute(1000, "wlan0", APP, False, "mist")])
        st.add_event(1000, "paused", "wlan0", APP, "firefox", "mist")
        with tempfile.TemporaryDirectory() as d:
            path = Path(d, "state.json")
            state.save_state(st, path)
            back = state.load_state(path)
        self.assertEqual(state.state_to_dict(back), state.state_to_dict(st))
        old = state.state_from_dict({"bindings": [state.state_to_dict(st)["bindings"][0]]})
        legacy = dict(state.state_to_dict(st)["bindings"][0])
        for key in ("restore", "network", "released"):
            legacy.pop(key)
        loaded = state.state_from_dict({"bindings": [legacy]}).bindings[0]
        self.assertEqual((loaded.restore, loaded.network, loaded.released), (True, None, False))
        self.assertTrue(old.bindings[0].released)

    def test_settings_default_auto_restore_on_route_on_start_off(self):
        st = state.State()
        self.assertEqual((st.setting(1000, "auto_restore"), st.setting(1000, "route_on_start")), (True, False))
        st.user_settings["1000"] = {"auto_restore": False}
        self.assertFalse(st.setting(1000, "auto_restore"))
        self.assertTrue(st.setting(2000, "auto_restore"))

    def test_malformed_values_are_dropped(self):
        st = state.state_from_dict({
            "egress": {"wlan0": "*default", "eth0": "", "bad name!": "eth0", "wlan1": "../x", "usb0": "wlan1"},
            "user_settings": {"1000": {"auto_restore": "yes", "route_on_start": True}, "x": {}},
            "saved_routes": [{"uid": 1, "iface": "wlan0", "app": APP}, {"uid": "1", "iface": "wlan0", "app": APP},
                             {"uid": 1, "iface": "wlan0", "app": "rel"}, {"uid": 1, "iface": "wlan0", "app": APP, "network": "a\nb"}],
            "events": [{"id": 1, "uid": 1, "kind": "bogus", "iface": "w", "app": APP},
                       {"id": 2, "uid": 1, "kind": "paused", "iface": "w", "app": APP}],
            "last_event_id": 1})
        self.assertEqual(st.egress, {"wlan0": "*default", "eth0": "", "usb0": "wlan1"})
        self.assertEqual(st.user_settings, {"1000": {"route_on_start": True}})
        self.assertEqual(len(st.saved_routes), 1)
        self.assertEqual([e.id for e in st.events], [2])
        self.assertEqual(st.last_event_id, 2)

    def test_the_event_ring_is_capped_and_ids_keep_rising(self):
        st = state.State()
        for n in range(state.MAX_EVENTS + 5):
            st.add_event(1000, "paused", "wlan0", APP, "x", None)
        self.assertEqual((len(st.events), st.events[-1].id, st.events[0].id), (state.MAX_EVENTS, state.MAX_EVENTS + 5, 6))

    def test_forgetting_an_interface_drops_its_egress(self):
        st = state.State(subnets={"wlan0": "10.200.1.0/24"}, egress={"wlan0": ""})
        st.forget_iface("wlan0")
        self.assertEqual(st.egress, {})


class HelperProtocolTests(unittest.TestCase):
    @staticmethod
    def check(action, params):
        return protocol.validate_request({"v": 1, "action": action, "params": params})[1]

    def test_bind_and_adopt_take_restore_network_and_auto_restore(self):
        for action in ("bind", "adopt"):
            params = self.check(action, {"iface": "wlan0", "app": APP, "restore": False, "network": "mist", "auto_restore": False})
            self.assertEqual((params["restore"], params["network"], params["auto_restore"]), (False, "mist", False))
            for bad in ({"restore": "x"}, {"network": ""}, {"network": 4}, {"network": "a\x00"}, {"auto_restore": 1},
                        {"network": "x" * 129}):
                with self.subTest(action=action, bad=bad), self.assertRaises(ValidationError):
                    self.check(action, {"iface": "wlan0", "app": APP, **bad})

    def test_running_policy_adopt_is_known_to_bind_only(self):
        self.assertEqual(self.check("bind", {"iface": "wlan0", "app": APP, "running_policy": "adopt"})["running_policy"], "adopt")
        with self.assertRaises(ValidationError):
            self.check("restart_app", {"iface": "wlan0", "app": APP, "running_policy": "adopt"})

    def test_move_app_policy_is_close_or_adopt(self):
        base = {"iface": "wlan0", "app": APP, "to": "eth0"}
        self.assertEqual(self.check("move_app", base)["running_policy"], "close")
        self.assertEqual(self.check("move_app", {**base, "running_policy": "adopt"})["running_policy"], "adopt")
        for bad in ("ask", "separate", 1):
            with self.assertRaises(ValidationError):
                self.check("move_app", {**base, "running_policy": bad})

    def test_remove_restore_and_restore_now(self):
        for action in ("remove_route", "restore_route"):
            self.assertEqual(self.check(action, {"iface": "wlan0", "app": APP}), {"iface": "wlan0", "app": APP})
            for bad in ({"iface": "wlan0"}, {"app": APP}, {"iface": "wlan0", "app": "x"}, {"iface": "wlan0", "app": APP, "x": 1}):
                with self.assertRaises(ValidationError):
                    self.check(action, bad)
        self.assertEqual(self.check("restore_now", {"iface": "wlan0"}), {"iface": "wlan0"})
        with self.assertRaises(ValidationError):
            self.check("restore_now", {})

    def test_set_route_options(self):
        self.assertEqual(self.check("set_route_options", {}), {"auto_restore": None, "route_on_start": None, "reconnect_on_move": None,
                                                           "routes": None})
        routes = [{"iface": "wlan0", "app": APP}, {"iface": "eth0", "app": APP, "restore": False, "network": "mist"}]
        clean = self.check("set_route_options", {"routes": routes, "route_on_start": True})
        self.assertEqual(clean["routes"][0], {"iface": "wlan0", "app": APP, "restore": True, "network": None})
        self.assertEqual(clean["routes"][1]["restore"], False)
        for bad in ({"routes": "x"}, {"routes": [1]}, {"routes": [{"iface": "wlan0"}]}, {"routes": [{"iface": "wlan0", "app": APP, "x": 1}]},
                    {"routes": [{"iface": "bad name", "app": APP}]}, {"auto_restore": "yes"},
                    {"routes": [{"iface": "wlan0", "app": APP}] * (protocol.MAX_ROUTE_LIST + 1)}):
            with self.subTest(bad=bad), self.assertRaises(ValidationError):
                self.check("set_route_options", bad)

    def test_batch_items_get_the_same_checks(self):
        ops = self.check("batch", {"ops": [{"op": "adopt", "iface": "wlan0", "app": APP, "network": "mist"}]})["ops"]
        self.assertEqual(ops[0]["network"], "mist")
        with self.assertRaises(ValidationError):
            self.check("batch", {"ops": [{"op": "adopt", "iface": "wlan0", "app": APP, "network": 5}]})


class HelperDispatchTests(unittest.TestCase):
    def dispatch(self, action, params):
        defaults = {"remove_route": {}, "restore_route": {}, "restore_now": {}, "set_route_options": {}}
        with mock.patch.object(server.state, "state_lock", return_value=mock.MagicMock()):
            return server._dispatch(action, protocol.validate_request({"v": 1, "action": action, "params": params})[1], USER)

    def test_every_new_action_reaches_the_engine_with_the_requesting_user(self):
        cases = [("remove_route", {"iface": "wlan0", "app": APP}, "remove_route"),
                 ("restore_route", {"iface": "wlan0", "app": APP}, "restore_route"),
                 ("restore_now", {"iface": "wlan0"}, "restore_now"),
                 ("set_route_options", {"route_on_start": True}, "set_route_options")]
        for action, params, target in cases:
            with self.subTest(action=action), mock.patch.object(server.engine, target, return_value={"ok": 1}) as fn:
                self.assertEqual(self.dispatch(action, params), {"ok": 1})
                self.assertIs(fn.call_args.kwargs["user"], USER)

    def test_these_actions_need_a_requesting_user(self):
        for action in ("remove_route", "restore_route", "restore_now", "set_route_options"):
            self.assertIn(action, server._USER_ACTIONS)
        response = server.handle(json.dumps({"v": 1, "action": "remove_route", "params": {"iface": "wlan0", "app": APP}}),
                                 euid=0, environ={})
        self.assertEqual(response["error"]["code"], "permission_denied")

    def test_bind_passes_the_route_options_down(self):
        with mock.patch.object(server.engine, "bind", return_value={}) as bind, \
                mock.patch.object(server.state, "state_lock", return_value=mock.MagicMock()):
            server._dispatch("bind", protocol.validate_request({"v": 1, "action": "bind", "params": {
                "iface": "wlan0", "app": APP, "restore": False, "network": "mist", "auto_restore": False}})[1], USER)
        self.assertEqual((bind.call_args.kwargs["restore_flag"], bind.call_args.kwargs["network"],
                          bind.call_args.kwargs["auto_restore"]), (False, "mist", False))

    def test_batch_adopt_passes_them_too(self):
        with mock.patch.object(server.engine, "adopt", return_value={}) as adopt:
            server._run_batch([{"op": "adopt", "iface": "wlan0", "app": APP, "restore": False, "network": "mist",
                                "auto_restore": True, "reconnect_on_move": False}], USER)
        self.assertEqual(adopt.call_args.kwargs, {"user": USER, "restore_flag": False, "network": "mist",
                                                  "auto_restore": True, "reconnect_on_move": False})


class EngineRouteTests(unittest.TestCase):
    def setUp(self):
        self.saved = []
        self.st = state.State(subnets={"wlan0": "10.200.1.0/24"})
        patches = {
            "load": mock.patch.object(engine.state, "load_state", side_effect=lambda *a: self.st),
            "save": mock.patch.object(engine.state, "save_state", side_effect=lambda st, *a: self.saved.append(st)),
            "apply": mock.patch.object(engine, "_apply_lane"),
            "live": mock.patch.object(engine, "_binding_live", return_value=True),
            "release": mock.patch.object(engine, "_release_plumbing", return_value=[5]),
            "pids": mock.patch.object(engine.adopt_sys, "read_group_pids", return_value=[]),
            "procs": mock.patch.object(engine.procs, "list_procs", return_value=[]),
            "teardown": mock.patch.object(engine, "_teardown_iface"),
            "pidsns": mock.patch.object(engine.procs, "pids_in_netns", return_value=[]),
        }
        self.m = {name: patch.start() for name, patch in patches.items()}
        for patch in patches.values():
            self.addCleanup(patch.stop)

    def test_removing_a_namespace_route_points_the_namespace_at_the_default_network(self):
        self.st.bindings = [binding()]
        self.st.saved_routes = [state.SavedRoute(1000, "wlan0", APP)]
        result = engine.remove_route("wlan0", APP, user=USER)
        self.assertEqual(result["outcome"], ["released"])
        self.assertTrue(self.st.bindings[0].released)
        self.assertEqual(self.st.egress, {"wlan0": state.DEFAULT_EGRESS})
        self.m["apply"].assert_called_once_with(self.st, "wlan0")
        self.assertEqual(self.st.saved_routes, [])
        self.assertEqual(len(self.saved), 1)

    def test_an_app_that_shares_the_namespace_blocks_the_removal(self):
        self.st.bindings = [binding(), binding(app="/usr/bin/other")]
        with self.assertRaises(ConflictError) as caught:
            engine.remove_route("wlan0", APP, user=USER)
        self.assertEqual(caught.exception.code, "shared_route")
        self.assertFalse(self.st.bindings[0].released)
        self.m["apply"].assert_not_called()

    def test_a_binding_with_nothing_running_is_just_dropped(self):
        self.m["live"].return_value = False
        self.st.bindings = [binding()]
        engine.remove_route("wlan0", APP, user=USER)
        self.assertEqual(self.st.bindings, [])
        self.m["teardown"].assert_called_once()
        self.m["apply"].assert_not_called()

    def test_removing_an_adopted_route_releases_it_and_forgets_the_record(self):
        self.st.adoptions = [adoption()]
        result = engine.remove_route("wlan0", APP, user=USER)
        self.assertEqual(result["outcome"], ["released"])
        self.assertEqual(self.st.adoptions, [])
        self.m["release"].assert_called_once()

    def test_another_users_route_is_not_touched(self):
        self.st.adoptions = [adoption(uid=2000)]
        self.st.bindings = [binding(uid=2000)]
        with self.assertRaises(Exception):
            engine.remove_route("wlan0", APP, user=USER)
        self.assertEqual(len(self.st.adoptions), 1)
        self.m["release"].assert_not_called()

    def test_restoring_a_released_binding_points_the_namespace_back(self):
        self.st.bindings = [binding(released=True)]
        self.st.egress = {"wlan0": state.DEFAULT_EGRESS}
        with mock.patch.object(engine, "_find_interface", return_value=mock.Mock(bindable=True)):
            result = engine.restore_route("wlan0", APP, user=USER)
        self.assertEqual(result, {"restored": "namespace"})
        self.assertFalse(self.st.bindings[0].released)
        self.assertEqual(self.st.egress, {})
        self.assertEqual(self.st.saved_routes[0].app, APP)

    def test_restoring_an_app_that_runs_outside_adopts_it(self):
        with mock.patch.object(engine, "adopt", return_value={"adoption": {}}) as adopt:
            result = engine.restore_route("wlan0", APP, user=USER, network="mist")
        self.assertEqual(result["restored"], "adopted")
        self.assertEqual(adopt.call_args.kwargs["network"], "mist")

    def test_set_route_options_replaces_the_users_list_and_updates_live_routes(self):
        self.st.saved_routes = [state.SavedRoute(1000, "wlan0", "/old"), state.SavedRoute(2000, "wlan0", "/theirs")]
        self.st.bindings = [binding()]
        self.st.adoptions = [adoption(iface="eth0")]
        routes = [{"iface": "wlan0", "app": APP, "restore": False, "network": "mist"},
                  {"iface": "eth0", "app": APP, "restore": False, "network": None}]
        out = engine.set_route_options(user=USER, auto_restore=False, route_on_start=True, routes=routes)
        self.assertEqual(out, {"settings": {"auto_restore": False, "route_on_start": True, "reconnect_on_move": True},
                               "routes": 2})
        self.assertEqual(sorted((r.uid, r.app) for r in self.st.saved_routes), [(1000, APP), (1000, APP), (2000, "/theirs")])
        self.assertEqual((self.st.bindings[0].restore, self.st.bindings[0].network), (False, "mist"))
        self.assertFalse(self.st.adoptions[0].restore)

    def test_set_route_options_without_routes_keeps_the_list(self):
        self.st.saved_routes = [state.SavedRoute(1000, "wlan0", APP)]
        engine.set_route_options(user=USER, route_on_start=True)
        self.assertEqual(len(self.st.saved_routes), 1)
        self.assertTrue(self.st.setting(1000, "route_on_start"))

    def test_bind_policy_adopt_with_only_namespace_processes_needs_a_restart(self):
        with mock.patch.object(engine, "adopt", side_effect=NotFoundError("none", code="not_running")), \
             mock.patch.object(engine, "_find_interface", return_value=mock.Mock(bindable=True)), \
             mock.patch.object(engine.apps, "get_handler", return_value=mock.Mock(comm_names=lambda a: [])), \
             mock.patch.object(engine.procs, "find_app_procs", return_value=[mock.Mock(pid=9)]), \
             mock.patch.object(engine, "_bound_app_pids", return_value=[]), \
             mock.patch("os.path.isdir", return_value=True), \
             self.assertRaises(ConflictError) as caught:
            engine.bind(APP, "wlan0", user=USER, env={}, running_policy="adopt")
        self.assertEqual(caught.exception.code, "needs_restart")

    def test_a_lane_holding_a_released_app_refuses_new_routes(self):
        self.st.bindings = [binding(released=True)]
        with self.assertRaises(ConflictError) as caught:
            engine._refuse_released_lane(self.st, "wlan0")
        self.assertEqual(caught.exception.code, "released_running")
        self.m["live"].return_value = False
        engine._refuse_released_lane(self.st, "wlan0")


class RestorePassTests(unittest.TestCase):
    """The watcher's restore pass with injected links: the same decisions as restore.plan_lane, applied."""

    def setUp(self):
        self.st = state.State(subnets={"wlan0": "10.200.1.0/24"})
        patches = [mock.patch.object(engine.state, "load_state", side_effect=lambda *a: self.st),
                   mock.patch.object(engine.state, "save_state"),
                   mock.patch.object(engine, "_apply_lane"),
                   mock.patch.object(engine, "_adoption_apply"),
                   mock.patch.object(engine, "_release_plumbing", return_value=[]),
                   mock.patch.object(engine.adopt_sys, "pause_policy"),
                   mock.patch.object(engine.adopt_sys, "read_group_pids", return_value=[])]
        self.m = [p.start() for p in patches]
        for p in patches:
            self.addCleanup(p.stop)
        self.apply_lane, self.adoption_apply, self.release, self.pause = self.m[2], self.m[3], self.m[4], self.m[5]
        self.gone = {}

    def run_pass(self, links, now=100.0, **kw):
        return engine.restore_pass(gone=self.gone, now=now, links=links, current={}, **kw)

    def links(self, **named):
        return {name: Link(name, *value) for name, value in named.items()}

    def kinds(self):
        return [(e.kind, e.app) for e in self.st.events]

    def test_nothing_to_watch_does_not_list_interfaces(self):
        with mock.patch.object(engine, "_links_now") as links:
            self.assertEqual(engine.restore_pass(), {})
        links.assert_not_called()

    def test_namespace_route_pauses_after_the_grace_time_then_comes_back(self):
        self.st.bindings = [binding(network="mist")]
        self.assertEqual(self.run_pass(self.links(), 100.0), {})
        self.assertEqual(self.st.egress, {})
        self.assertEqual(self.run_pass(self.links(), 102.0), {"paused": ["firefox"]})
        self.assertEqual(self.st.egress, {"wlan0": ""})
        self.assertEqual(self.run_pass(self.links(), 104.0), {})                  # nothing new while it is away
        self.assertEqual(self.kinds(), [("paused", APP)])
        report = self.run_pass(self.links(wlan0=(True, "mist")), 106.0)
        self.assertEqual(report, {"restored": ["firefox"]})
        self.assertEqual(self.st.egress, {})
        self.assertEqual(self.kinds(), [("paused", APP), ("restored", APP)])

    def test_a_short_flap_makes_no_noise(self):
        self.st.bindings = [binding()]
        self.run_pass(self.links(), 100.0)
        self.assertEqual(self.run_pass(self.links(wlan0=(True, None)), 101.0), {})
        self.assertEqual((self.st.events, self.st.egress), ([], {}))
        self.apply_lane.assert_not_called()

    def test_another_network_on_the_same_adapter_blocks_at_once(self):
        self.st.bindings = [binding(network="mist")]
        self.assertEqual(self.run_pass(self.links(wlan0=(True, "cafe"))), {"paused": ["firefox"]})
        self.assertEqual(self.st.egress, {"wlan0": ""})

    def test_the_same_network_on_a_renamed_adapter_moves_the_namespace(self):
        self.st.bindings = [binding(network="mist")]
        ls = self.links(wlp3s0=(True, "mist"))
        self.run_pass(ls, 100.0)
        self.assertEqual(self.run_pass(ls, 102.0), {"restored": ["firefox"]})
        self.assertEqual(self.st.egress, {"wlan0": "wlp3s0"})
        self.apply_lane.assert_called_once()

    def test_auto_restore_off_takes_the_route_off_and_saves_nothing_for_restoring(self):
        self.st.bindings = [binding(network="mist")]
        self.st.saved_routes = [state.SavedRoute(1000, "wlan0", APP, True, "mist")]
        self.st.user_settings = {"1000": {"auto_restore": False}}
        self.run_pass(self.links(), 100.0)
        self.assertEqual(self.run_pass(self.links(), 102.0), {"removed": ["firefox"]})
        self.assertTrue(self.st.bindings[0].released)
        self.assertEqual((self.st.egress, self.st.saved_routes), ({"wlan0": state.DEFAULT_EGRESS}, []))
        self.assertEqual(self.kinds(), [("removed", APP)])
        self.assertEqual(self.run_pass(self.links(wlan0=(True, "mist")), 110.0), {})        # a released route stays released

    def test_a_route_with_restore_off_behaves_like_auto_restore_off(self):
        self.st.bindings = [binding(restore=False)]
        self.run_pass(self.links(), 100.0)
        self.assertEqual(self.run_pass(self.links(), 102.0), {"removed": ["firefox"]})

    def test_one_users_setting_does_not_decide_for_another(self):
        self.st.bindings = [binding(uid=1000), binding(uid=2000, app="/usr/bin/vlc")]
        self.st.user_settings = {"1000": {"auto_restore": False}}
        self.run_pass(self.links(), 100.0)
        self.assertEqual(self.run_pass(self.links(), 102.0), {"paused": ["firefox", "firefox"]})   # 2000 wants restore

    def test_restore_now_acts_at_once_and_only_to_put_things_back(self):
        self.st.bindings = [binding(network="mist")]
        self.st.egress = {"wlan0": ""}
        self.assertEqual(self.run_pass(self.links(), 100.0, only_iface="wlan0", uid=1000, immediate=True), {})
        report = self.run_pass(self.links(wlan0=(True, "mist")), 100.0, only_iface="wlan0", uid=1000, immediate=True)
        self.assertEqual(report, {"restored": ["firefox"]})
        self.assertEqual(engine.restore_now.__name__, "restore_now")

    def test_restore_now_ignores_other_lanes_and_users(self):
        self.st.bindings = [binding(), binding(iface="eth0", app="/usr/bin/b")]
        self.st.egress = {"wlan0": "", "eth0": ""}
        self.run_pass(self.links(wlan0=(True, None), eth0=(True, None)), only_iface="wlan0", uid=1000, immediate=True)
        self.assertEqual(self.st.egress, {"eth0": ""})
        self.run_pass(self.links(eth0=(True, None)), only_iface="eth0", uid=2000, immediate=True)
        self.assertEqual(self.st.egress, {"eth0": ""})

    def test_adoption_pauses_resumes_and_follows_its_network(self):
        self.st.adoptions = [adoption(network="mist")]
        self.run_pass(self.links(), 100.0)
        self.assertEqual(self.run_pass(self.links(), 102.0), {"paused": ["firefox"]})
        self.assertTrue(self.st.adoptions[0].paused)
        self.pause.assert_called_once_with(1)
        self.assertEqual(self.run_pass(self.links(wlan0=(True, "mist")), 104.0), {"restored": ["firefox"]})
        self.assertFalse(self.st.adoptions[0].paused)
        self.run_pass(self.links(wlp3s0=(True, "mist")), 110.0)
        self.assertEqual(self.run_pass(self.links(wlp3s0=(True, "mist")), 112.0), {"restored": ["firefox"]})
        self.assertEqual(self.st.adoptions[0].egress, "wlp3s0")
        self.assertEqual(self.adoption_apply.call_args.args[1], "wlp3s0")
        self.run_pass(self.links(wlan0=(True, "mist"), wlp3s0=(True, "mist")), 114.0)        # the home adapter is back
        self.assertIsNone(self.st.adoptions[0].egress)

    def test_adoption_without_restore_is_released_and_forgotten(self):
        self.st.adoptions = [adoption(restore=False)]
        self.st.saved_routes = [state.SavedRoute(1000, "wlan0", APP)]
        self.run_pass(self.links(), 100.0)
        self.assertEqual(self.run_pass(self.links(), 102.0), {"removed": ["firefox"]})
        self.assertEqual((self.st.adoptions, self.st.saved_routes), ([], []))
        self.release.assert_called_once()

    def test_a_failing_adoption_does_not_stop_the_rest(self):
        self.st.adoptions = [adoption(network="mist")]
        self.st.adoptions[0].paused = True
        self.adoption_apply.side_effect = engine.InterMuxError("nft failed")
        self.assertEqual(self.run_pass(self.links(wlan0=(True, "mist"))), {})


class RouteOnStartTests(unittest.TestCase):
    def test_only_saved_apps_of_users_who_turned_it_on_are_routed(self):
        st = state.State(saved_routes=[state.SavedRoute(1000, "wlan0", APP, True, None),
                                       state.SavedRoute(2000, "wlan0", APP, True, None)],
                         user_settings={"1000": {"route_on_start": True}})
        new = [restore.NewProc(10, 1000, "", "firefox"), restore.NewProc(11, 2000, "", "firefox"),
               restore.NewProc(12, 1000, "", "vlc")]
        with mock.patch.object(engine.state, "load_state", return_value=st), \
             mock.patch.object(engine.apps, "get_handler", return_value=mock.Mock(comm_names=lambda a: ["firefox"])), \
             mock.patch.object(engine, "session_user", return_value=USER), \
             mock.patch.object(engine, "adopt", return_value={}) as adopt:
            out = engine.route_new_processes(new, links={"wlan0": Link("wlan0", True, None)})
        self.assertEqual(out, {"routed_on_start": ["firefox"]})
        adopt.assert_called_once()
        self.assertEqual((adopt.call_args.args, adopt.call_args.kwargs["user"]), (("wlan0", APP), USER))

    def test_nothing_is_listed_when_nobody_wants_it(self):
        st = state.State(saved_routes=[state.SavedRoute(1000, "wlan0", APP)])
        with mock.patch.object(engine.state, "load_state", return_value=st), \
             mock.patch.object(engine, "_links_now") as links:
            self.assertEqual(engine.route_new_processes([restore.NewProc(1, 1000, "", "firefox")]), {})
        links.assert_not_called()

    def test_an_already_routed_app_is_not_an_error(self):
        st = state.State(saved_routes=[state.SavedRoute(1000, "wlan0", APP)], user_settings={"1000": {"route_on_start": True}})
        with mock.patch.object(engine.state, "load_state", return_value=st), \
             mock.patch.object(engine.apps, "get_handler", return_value=mock.Mock(comm_names=lambda a: ["firefox"])), \
             mock.patch.object(engine, "session_user", return_value=USER), \
             mock.patch.object(engine, "adopt", side_effect=ConflictError("again", code="already_adopted")):
            self.assertEqual(engine.route_new_processes([restore.NewProc(1, 1000, "", "firefox")],
                                                        links={"wlan0": Link("wlan0", True, None)}), {})


class StartScannerTests(unittest.TestCase):
    def make_proc(self, root, pid, uid_dir_owner=None, comm="firefox"):
        d = Path(root, str(pid))
        d.mkdir()
        (d / "comm").write_text(comm + "\n")
        (d / "exe").symlink_to("/usr/bin/true")

    def test_the_first_pass_only_records_and_later_passes_report_new_processes(self):
        import os
        with tempfile.TemporaryDirectory() as root:
            self.make_proc(root, 100)
            scanner = watch.StartScanner(root)
            me = Path(root, "100").stat().st_uid
            self.assertEqual(scanner.scan({me}), [])
            self.make_proc(root, 101, comm="vlc")
            found = scanner.scan({me})
            self.assertEqual([(p.pid, p.comm, p.exe, p.uid) for p in found], [(101, "vlc", os.path.realpath("/usr/bin/true"), me)])
            self.assertEqual(scanner.scan({me}), [])                  # each process is reported once

    def test_other_users_and_empty_wishes_cost_nothing(self):
        with tempfile.TemporaryDirectory() as root:
            scanner = watch.StartScanner(root)
            scanner.scan(set())
            self.make_proc(root, 5)
            me = Path(root, "5").stat().st_uid
            with mock.patch.object(watch.os, "readlink") as readlink:
                self.assertEqual(scanner.scan({me + 1}), [])
            readlink.assert_not_called()
            self.make_proc(root, 6)
            self.assertEqual(scanner.scan(set()), [])

    def test_users_that_want_route_on_start(self):
        st = state.State(saved_routes=[state.SavedRoute(1000, "wlan0", APP), state.SavedRoute(2000, "wlan0", APP, False),
                                       state.SavedRoute(3000, "wlan0", APP)],
                         user_settings={"1000": {"route_on_start": True}, "2000": {"route_on_start": True}})
        self.assertEqual(watch.start_users(st), {1000})

    def test_run_once_calls_the_restore_and_start_steps_under_the_lock(self):
        order = []
        lock = mock.MagicMock()
        with mock.patch.object(watch.state, "state_lock", return_value=lock):
            report = watch.run_once(
                teardown=lambda: order.append("teardown") or {}, refresh=lambda: order.append("refresh") or {},
                check=lambda: True, routes=lambda: True, refresh_adoptions=lambda: order.append("adoptions") or {},
                restore_routes=lambda: order.append("restore") or {"restored": ["x"]}, live=lambda: True,
                new_processes=lambda: [restore.NewProc(1, 1, "", "x")],
                route_new=lambda new: order.append("start") or {"routed_on_start": ["x"]})
        self.assertEqual(order, ["teardown", "restore", "refresh", "adoptions", "start"])
        self.assertEqual((report["restored"], report["routed_on_start"]), (["x"], ["x"]))

    def test_run_once_does_nothing_when_nothing_is_wanted(self):
        report = watch.run_once(check=lambda: False, routes=lambda: False, live=lambda: False, new_processes=lambda: [])
        self.assertEqual(report, {})


if __name__ == "__main__":
    unittest.main()
