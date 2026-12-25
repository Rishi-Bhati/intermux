"""Moving an app that InterMux started to another lane without restarting it (Linux).

The app cannot leave its namespace, so the namespace's way out (`egress`) is pointed at the new lane and the
binding is handled as a route on that lane (`moved_to`). System calls are replaced."""
from __future__ import annotations

import tempfile
import unittest
from pathlib import Path
from unittest import mock

from intermux import engine, gui_bridge, state
from intermux.errors import ConflictError, NotFoundError
from intermux.restore import Link
from intermux.system.procs import Proc
from intermux.system.session import UserInfo

USER = UserInfo(uid=1000, gid=1000, username="u", home="/home/u")
APP = "/usr/bin/firefox"
OTHER = "/usr/bin/vlc"


def binding(iface="wlan0", app=APP, **kw):
    return state.Binding(iface=iface, app=app, app_name=app.rsplit("/", 1)[-1], namespace="ns_00000001",
                         subnet="10.200.1.0/24", table=1001, priority=1001, pid=kw.pop("pid", 50),
                         uid=kw.pop("uid", 1000), **kw)


class StateTests(unittest.TestCase):
    def test_moved_to_round_trips_and_names_the_lane(self):
        st = state.State(bindings=[binding(moved_to="eth0")], subnets={"wlan0": "10.200.1.0/24"},
                         egress={"wlan0": "eth0"})
        with tempfile.TemporaryDirectory() as d:
            path = Path(d, "state.json")
            state.save_state(st, path)
            back = state.load_state(path)
        self.assertEqual(state.state_to_dict(back), state.state_to_dict(st))
        self.assertEqual((back.bindings[0].iface, back.bindings[0].lane), ("wlan0", "eth0"))
        self.assertIs(back.find_binding("eth0", APP), back.bindings[0])
        self.assertIsNone(back.find_binding("wlan0", APP))
        self.assertEqual(back.bindings_for_iface("wlan0"), back.bindings)       # the namespace is still wlan0's

    def test_old_files_and_bad_values_mean_not_moved(self):
        item = state.state_to_dict(state.State(bindings=[binding()]))["bindings"][0]
        item.pop("moved_to")
        self.assertIsNone(state.state_from_dict({"bindings": [item]}).bindings[0].moved_to)
        for bad in ("../x", "wlan0", 5, "a b", ""):
            loaded = state.state_from_dict({"bindings": [dict(item, moved_to=bad)]}).bindings[0]
            self.assertIsNone(loaded.moved_to, bad)
            self.assertEqual(loaded.lane, "wlan0")


class Base(unittest.TestCase):
    def setUp(self):
        self.saved = []
        self.st = state.State(subnets={"wlan0": "10.200.1.0/24"})
        patches = {
            "load": mock.patch.object(engine.state, "load_state", side_effect=lambda *a: self.st),
            "save": mock.patch.object(engine.state, "save_state", side_effect=lambda st, *a: self.saved.append(st)),
            "apply": mock.patch.object(engine, "_apply_lane"),
            "live": mock.patch.object(engine, "_binding_live", return_value=True),
            "iface": mock.patch.object(engine, "_find_interface", return_value=mock.Mock(bindable=True)),
            "pids": mock.patch.object(engine, "_binding_pids", return_value=[50]),
            "procs": mock.patch.object(engine.procs, "list_procs", return_value=[]),
            "pidsns": mock.patch.object(engine.procs, "pids_in_netns", return_value=[]),
            "teardown": mock.patch.object(engine, "_teardown_iface"),
        }
        self.m = {name: patch.start() for name, patch in patches.items()}
        for patch in patches.values():
            self.addCleanup(patch.stop)

    def move(self, iface, to, **kw):
        return engine.move_app(iface, APP, to, user=USER, env={}, running_policy="adopt", **kw)


class MoveTests(Base):
    def test_an_app_alone_in_its_namespace_moves_without_a_restart(self):
        self.st.bindings = [binding()]
        self.st.saved_routes = [state.SavedRoute(1000, "wlan0", APP, True, "home")]
        result = self.move("wlan0", "eth0", restore_flag=False, network="office")
        self.assertEqual((result["moved_from"], result["live"], result["moved_pids"]), ("wlan0", True, [50]))
        b = self.st.bindings[0]
        self.assertEqual((b.iface, b.moved_to, b.lane, b.restore, b.network), ("wlan0", "eth0", "eth0", False, "office"))
        self.assertEqual(self.st.egress, {"wlan0": "eth0"})
        self.m["apply"].assert_called_once_with(self.st, "wlan0")
        self.assertEqual([(r.iface, r.app, r.restore, r.network) for r in self.st.saved_routes],
                         [("eth0", APP, False, "office")])
        self.assertEqual(len(self.saved), 1)
        self.assertIs(self.st.find_binding("eth0", APP), b)

    def test_moving_back_puts_the_normal_way_out_back(self):
        self.st.bindings = [binding(moved_to="eth0")]
        self.st.egress = {"wlan0": "eth0"}
        self.st.saved_routes = [state.SavedRoute(1000, "eth0", APP)]
        self.move("eth0", "wlan0")
        b = self.st.bindings[0]
        self.assertEqual((b.moved_to, b.lane), (None, "wlan0"))
        self.assertEqual(self.st.egress, {})
        self.assertEqual([(r.iface, r.app) for r in self.st.saved_routes], [("wlan0", APP)])
        self.m["apply"].assert_called_once_with(self.st, "wlan0")

    def test_moving_on_to_a_third_lane(self):
        self.st.bindings = [binding(moved_to="eth0")]
        self.st.egress = {"wlan0": "eth0"}
        self.move("eth0", "usb0")
        self.assertEqual((self.st.bindings[0].lane, self.st.egress), ("usb0", {"wlan0": "usb0"}))

    def test_an_app_that_shares_the_namespace_needs_a_restart(self):
        self.st.bindings = [binding(), binding(app=OTHER, pid=51)]
        with self.assertRaises(ConflictError) as caught:
            self.move("wlan0", "eth0")
        self.assertEqual(caught.exception.code, "needs_restart")
        self.assertIn("vlc", str(caught.exception))
        self.assertEqual((self.st.egress, self.saved), ({}, []))
        self.m["apply"].assert_not_called()

    def test_a_neighbour_that_has_exited_does_not_count(self):
        self.st.bindings = [binding(), binding(app=OTHER, pid=51)]
        self.m["live"].side_effect = lambda st, b, table=None: b.app == APP
        self.move("wlan0", "eth0")
        self.assertEqual(self.st.egress, {"wlan0": "eth0"})

    def test_a_released_neighbour_counts(self):
        self.st.bindings = [binding(), binding(app=OTHER, pid=51, released=True)]
        with self.assertRaises(ConflictError) as caught:
            self.move("wlan0", "eth0")
        self.assertEqual(caught.exception.code, "needs_restart")

    def test_an_app_that_is_not_running_is_not_moved(self):
        self.m["live"].return_value = False
        self.st.bindings = [binding()]
        with self.assertRaises(NotFoundError) as caught:
            self.move("wlan0", "eth0")
        self.assertEqual(caught.exception.code, "not_running")

    def test_a_target_that_cannot_be_used_is_refused_before_anything_changes(self):
        self.m["iface"].return_value = mock.Mock(bindable=False)
        self.st.bindings = [binding()]
        with self.assertRaises(ConflictError) as caught:
            self.move("wlan0", "eth0")
        self.assertEqual(caught.exception.code, "not_bindable")
        self.assertEqual(self.st.egress, {})

    def test_an_app_already_on_the_target_lane_is_refused(self):
        elsewhere = binding(iface="eth0", app=APP)
        elsewhere.namespace = "ns_00000002"
        self.st.bindings = [binding(), elsewhere]
        with self.assertRaises(ConflictError) as caught:
            self.move("wlan0", "eth0")
        self.assertEqual(caught.exception.code, "already_adopted")

    def test_another_users_app_is_not_moved(self):
        self.st.bindings = [binding(uid=2000)]
        with self.assertRaises(Exception):
            self.move("wlan0", "eth0")
        self.assertEqual(self.st.egress, {})

    def test_live_move_is_possible_only_while_alone(self):
        b = binding()
        self.st.bindings = [b]
        self.assertTrue(engine.live_move_possible(self.st, b))
        self.st.bindings = [b, binding(app=OTHER, pid=51)]
        self.assertFalse(engine.live_move_possible(self.st, b))
        b.released = True
        self.st.bindings = [b]
        self.assertFalse(engine.live_move_possible(self.st, b))


class RouteOpsTests(Base):
    def test_remove_and_undo_follow_the_lane_it_was_moved_to(self):
        self.st.bindings = [binding(moved_to="eth0")]
        self.st.egress = {"wlan0": "eth0"}
        self.st.saved_routes = [state.SavedRoute(1000, "eth0", APP)]
        out = engine.remove_route("eth0", APP, user=USER)
        self.assertEqual(out["outcome"], ["released"])
        self.assertTrue(self.st.bindings[0].released)
        self.assertEqual((self.st.egress, self.st.saved_routes), ({"wlan0": state.DEFAULT_EGRESS}, []))
        result = engine.restore_route("eth0", APP, user=USER)
        self.assertEqual(result, {"restored": "namespace"})
        self.assertFalse(self.st.bindings[0].released)
        self.assertEqual(self.st.egress, {"wlan0": "eth0"})          # not the namespace's own interface
        self.assertEqual([(r.iface, r.app) for r in self.st.saved_routes], [("eth0", APP)])

    def test_remove_on_the_old_lane_finds_nothing(self):
        self.st.bindings = [binding(moved_to="eth0")]
        self.assertEqual(engine.remove_route("wlan0", APP, user=USER)["outcome"], [])
        self.assertFalse(self.st.bindings[0].released)

    def test_set_route_options_updates_a_moved_route_by_its_lane(self):
        self.st.bindings = [binding(moved_to="eth0")]
        engine.set_route_options(user=USER, routes=[{"iface": "eth0", "app": APP, "restore": False, "network": "x"}])
        self.assertEqual((self.st.bindings[0].restore, self.st.bindings[0].network), (False, "x"))

    def test_stop_app_works_on_the_moved_lane(self):
        self.st.bindings = [binding(moved_to="eth0")]
        with mock.patch.object(engine.procs, "descendants", return_value=[50]), \
             mock.patch.object(engine.procs, "terminate", return_value=[]):
            self.assertEqual(engine.stop_app("eth0", APP, uid=1000), {"stopped": [50], "still_running": []})
        with self.assertRaises(NotFoundError):
            engine.stop_app("wlan0", APP, uid=1000)

    def test_restart_app_starts_it_again_on_the_moved_lane(self):
        self.st.bindings = [binding(moved_to="eth0")]
        with mock.patch.object(engine.procs, "descendants", return_value=[50]), \
             mock.patch.object(engine.procs, "terminate", return_value=[]), \
             mock.patch.object(engine, "bind", return_value={}) as bind:
            engine.restart_app("eth0", APP, user=USER, env={})
            with self.assertRaises(NotFoundError):
                engine.restart_app("wlan0", APP, user=USER, env={})
        self.assertEqual([call.args for call in bind.call_args_list], [(APP, "eth0")])


class BindTests(Base):
    def test_a_new_route_on_the_namespace_lane_is_refused_while_a_moved_app_runs(self):
        self.st.bindings = [binding(moved_to="eth0")]
        with self.assertRaises(ConflictError) as caught:
            engine._refuse_moved_lane(self.st, "wlan0", OTHER)
        self.assertEqual(caught.exception.code, "moved_running")

    def test_the_same_app_already_on_the_lane_is_refused(self):
        self.st.bindings = [binding(moved_to="eth0")]
        with self.assertRaises(ConflictError) as caught:
            engine._refuse_moved_lane(self.st, "eth0", APP)
        self.assertEqual(caught.exception.code, "already_adopted")
        engine._refuse_moved_lane(self.st, "eth0", OTHER)               # another app may use the lane

    def test_a_moved_app_that_has_exited_is_forgotten_by_a_new_route(self):
        self.m["live"].return_value = False
        self.st.bindings = [binding(moved_to="eth0"), binding(iface="usb0", app=OTHER, pid=60)]
        engine._refuse_moved_lane(self.st, "wlan0", OTHER)
        engine._drop_dead_moved(self.st, "wlan0", OTHER)
        self.assertEqual([b.app for b in self.st.bindings], [OTHER])
        self.st.bindings = [binding(moved_to="eth0")]
        engine._drop_dead_moved(self.st, "eth0", APP)
        self.assertEqual(self.st.bindings, [])

    def test_a_moved_app_that_runs_is_not_forgotten(self):
        self.st.bindings = [binding(moved_to="eth0")]
        engine._drop_dead_moved(self.st, "eth0", APP)
        self.assertEqual(len(self.st.bindings), 1)


class RestorePassTests(unittest.TestCase):
    """The watcher follows the lane the app was moved to."""

    def setUp(self):
        self.st = state.State(subnets={"wlan0": "10.200.1.0/24"}, bindings=[binding(moved_to="eth0", network="office")],
                              egress={"wlan0": "eth0"})
        patches = [mock.patch.object(engine.state, "load_state", side_effect=lambda *a: self.st),
                   mock.patch.object(engine.state, "save_state"),
                   mock.patch.object(engine, "_apply_lane")]
        self.m = [p.start() for p in patches]
        for p in patches:
            self.addCleanup(p.stop)
        self.apply_lane = self.m[2]
        self.gone = {}

    def run_pass(self, links, now=100.0, **kw):
        return engine.restore_pass(gone=self.gone, now=now, links=links, current={}, **kw)

    def links(self, **named):
        return {name: Link(name, *value) for name, value in named.items()}

    def test_nothing_happens_while_the_target_lane_is_up(self):
        self.assertEqual(self.run_pass(self.links(eth0=(True, "office"))), {})
        self.assertEqual(self.st.egress, {"wlan0": "eth0"})
        self.apply_lane.assert_not_called()

    def test_it_pauses_when_the_target_goes_away_and_resumes_when_it_returns(self):
        self.assertEqual(self.run_pass(self.links(), 100.0), {})                         # grace time
        self.assertEqual(self.run_pass(self.links(), 102.0), {"paused": ["firefox"]})
        self.assertEqual(self.st.egress, {"wlan0": ""})
        self.assertEqual([(e.kind, e.iface) for e in self.st.events], [("paused", "eth0")])   # named by its lane
        self.assertEqual(self.run_pass(self.links(), 104.0), {})
        self.assertEqual(self.run_pass(self.links(eth0=(True, "office")), 106.0), {"restored": ["firefox"]})
        self.assertEqual(self.st.egress, {"wlan0": "eth0"})                              # the target, not wlan0
        self.assertEqual([(e.kind, e.iface) for e in self.st.events], [("paused", "eth0"), ("restored", "eth0")])

    def test_the_original_lane_coming_back_does_not_pull_it_home(self):
        self.run_pass(self.links(), 100.0)
        self.run_pass(self.links(), 102.0)
        self.run_pass(self.links(wlan0=(True, "home")), 104.0)
        self.assertEqual(self.st.egress, {"wlan0": ""})

    def test_the_same_network_on_another_adapter_takes_over(self):
        ls = self.links(usb0=(True, "office"))
        self.run_pass(ls, 100.0)
        self.assertEqual(self.run_pass(ls, 102.0), {"restored": ["firefox"]})
        self.assertEqual(self.st.egress, {"wlan0": "usb0"})
        self.run_pass(self.links(usb0=(True, "office"), eth0=(True, "office")), 104.0)
        self.assertEqual(self.st.egress, {"wlan0": "eth0"})

    def test_without_restoring_it_falls_back_to_the_default_network(self):
        self.st.bindings[0].restore = False
        self.st.saved_routes = [state.SavedRoute(1000, "eth0", APP, False, "office")]
        self.run_pass(self.links(), 100.0)
        self.assertEqual(self.run_pass(self.links(), 102.0), {"removed": ["firefox"]})
        self.assertTrue(self.st.bindings[0].released)
        self.assertEqual((self.st.egress, self.st.saved_routes), ({"wlan0": state.DEFAULT_EGRESS}, []))
        self.assertEqual([(e.kind, e.iface) for e in self.st.events], [("removed", "eth0")])

    def test_restore_now_on_the_moved_lane(self):
        self.st.egress = {"wlan0": ""}
        report = self.run_pass(self.links(eth0=(True, "office")), only_iface="eth0", uid=1000, immediate=True)
        self.assertEqual(report, {"restored": ["firefox"]})
        self.assertEqual(self.st.egress, {"wlan0": "eth0"})
        self.assertEqual(self.run_pass(self.links(), only_iface="wlan0", uid=1000, immediate=True), {})


class SnapshotTests(unittest.TestCase):
    def rows(self, bindings, table):
        data = state.State(bindings=bindings, egress={"wlan0": "eth0"})
        with mock.patch.object(gui_bridge.procs, "list_procs", return_value=table), \
             mock.patch.object(gui_bridge.procs, "netns_inode", return_value=7):
            return gui_bridge._bindings(data, 1000)

    def test_a_moved_app_is_listed_on_its_lane_and_may_move_again(self):
        table = [Proc(50, 1, "firefox", 1000, APP, 7)]
        rows = self.rows([binding(moved_to="eth0")], table)
        self.assertEqual([(r["iface"], r["running"], r["live_move"]) for r in rows], [("eth0", True, True)])

    def test_live_move_is_false_while_another_app_shares_the_namespace(self):
        table = [Proc(50, 1, "firefox", 1000, APP, 7), Proc(51, 1, "vlc", 1000, OTHER, 7)]
        rows = self.rows([binding(), binding(app=OTHER, pid=51)], table)
        self.assertEqual([(r["name"], r["live_move"]) for r in rows], [("firefox", False), ("vlc", False)])

    def test_live_move_is_true_again_once_the_neighbour_exits(self):
        table = [Proc(50, 1, "firefox", 1000, APP, 7)]
        rows = self.rows([binding(), binding(app=OTHER, pid=51)], table)
        self.assertEqual([(r["name"], r["running"], r["live_move"]) for r in rows],
                         [("firefox", True, True), ("vlc", False, False)])

    def test_released_apps_are_not_listed(self):
        self.assertEqual(self.rows([binding(released=True, moved_to="eth0")], [Proc(50, 1, "firefox", 1000, APP, 7)]), [])


if __name__ == "__main__":
    unittest.main()
