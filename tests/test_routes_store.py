"""The per-user saved routes file."""
from __future__ import annotations

import json
import os
import stat
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from intermux import routes
from intermux.ui.history import History, Item


def route(app="/usr/bin/firefox", iface="wlan0", **kw):
    return routes.Route(app=app, name=kw.pop("name", os.path.basename(app)), iface=iface, **kw)


class AtomicWriteTests(unittest.TestCase):
    def test_file_is_written_with_mode_0600_and_no_temp_files_are_left(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d, "intermux", "routes.json")
            store = routes.Store(path)
            store.edit(lambda data: routes.save_route(data, route()))
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o600)
            self.assertEqual([p.name for p in path.parent.iterdir()], ["routes.json"])
            self.assertEqual(json.loads(path.read_text())["routes"][0]["app"], "/usr/bin/firefox")

    def test_a_failed_write_keeps_the_old_file_and_removes_the_temp_file(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d, "routes.json")
            routes.write_atomic(path, '{"version": 1}')
            with mock.patch.object(routes.os, "replace", side_effect=OSError("disk full")):
                with self.assertRaises(OSError):
                    routes.write_atomic(path, "new content")
            self.assertEqual(path.read_text(), '{"version": 1}')
            self.assertEqual([p.name for p in Path(d).iterdir()], ["routes.json"])

    def test_the_data_is_synced_before_the_rename(self):
        order = []
        with tempfile.TemporaryDirectory() as d:
            real_fsync, real_replace = os.fsync, os.replace
            with mock.patch.object(routes.os, "fsync", side_effect=lambda fd: (order.append("fsync"), real_fsync(fd))[1]), \
                 mock.patch.object(routes.os, "replace", side_effect=lambda a, b: (order.append("replace"), real_replace(a, b))[1]):
                routes.write_atomic(Path(d, "r.json"), "{}")
        self.assertEqual(order[:2], ["fsync", "replace"])

    def test_config_home_decides_the_path(self):
        with mock.patch.dict(os.environ, {"XDG_CONFIG_HOME": "/tmp/cfg"}):
            self.assertEqual(routes.default_path(), Path("/tmp/cfg/intermux/routes.json"))
        with mock.patch.dict(os.environ, {"XDG_CONFIG_HOME": "relative"}), \
             mock.patch.object(routes.os.path, "expanduser", return_value="/home/u"):
            self.assertEqual(routes.default_path(), Path("/home/u/.config/intermux/routes.json"))


class CorruptFileTests(unittest.TestCase):
    def test_garbage_gives_defaults_and_a_bad_copy(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d, "routes.json")
            path.write_text("{not json")
            data = routes.Store(path, history_path=Path(d, "none")).read()
            self.assertEqual((data.routes, data.settings), ([], routes.DEFAULT_SETTINGS))
            self.assertEqual(Path(d, "routes.json.bad").read_text(), "{not json")
            self.assertFalse(path.exists())

    def test_a_json_list_is_corrupt_too(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d, "routes.json")
            path.write_text("[]")
            self.assertEqual(routes.Store(path, history_path=Path(d, "none")).read().routes, [])
            self.assertTrue(Path(d, "routes.json.bad").exists())

    def test_bad_entries_are_dropped_and_good_ones_kept(self):
        raw = {"routes": [{"app": "relative", "iface": "wlan0"}, {"app": "/usr/bin/a", "iface": "bad name!"},
                          {"app": "/usr/bin/ok", "iface": "wlan0", "running_choice": "weird", "restore": "yes",
                           "network": "mist", "limit": {"down": 5, "up": -1}},
                          {"app": "/usr/bin/ok", "iface": "wlan0"}, 5],
               "settings": {"auto_restore": "no", "route_on_start": True, "other": 1},
               "notices": [{"id": 0, "text": "x"}, {"id": 4, "text": "kept"}], "last_notice_id": 2}
        data = routes.data_from_dict(raw)
        self.assertEqual([(r.app, r.running_choice, r.restore, r.network, r.limit) for r in data.routes],
                         [("/usr/bin/ok", "ask", True, "mist", {"down": 5.0, "up": None})])
        self.assertEqual(data.settings, {"auto_restore": True, "route_on_start": True, "reconnect_on_move": True})
        self.assertEqual((len(data.notices), data.last_notice_id), (1, 4))


class MigrationTests(unittest.TestCase):
    def test_recent_apps_come_over_from_the_old_history_file_once(self):
        with tempfile.TemporaryDirectory() as d:
            history = Path(d, "history.json")
            History(history).add(Item("/usr/bin/firefox", "Firefox", "wlan0", "1.1.1.1"))
            store = routes.Store(Path(d, "routes.json"), history_path=history)
            data = store.read()
            self.assertEqual([(r.app, r.iface, r.dns) for r in data.recent], [("/usr/bin/firefox", "wlan0", "1.1.1.1")])
            store.edit(lambda data: routes.add_recent(data, routes.Recent("/usr/bin/vlc", "VLC")))
            History(history).add(Item("/usr/bin/other", "Other"))     # changes after the first run are ignored
            self.assertEqual([r.app for r in store.read().recent], ["/usr/bin/vlc", "/usr/bin/firefox"])
            self.assertTrue(history.exists())          # the old file is left alone

    def test_no_history_means_no_recents(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(routes.Store(Path(d, "r.json"), history_path=Path(d, "missing")).read().recent, [])


class ChangeTests(unittest.TestCase):
    def test_remove_keeps_twenty_newest_first_and_forget_deletes(self):
        data = routes.Data()
        for n in range(25):
            routes.save_route(data, route(app=f"/usr/bin/a{n}"))
            routes.remove_route(data, "wlan0", f"/usr/bin/a{n}", now=1000 + n)
        self.assertEqual(len(data.removed), 20)
        self.assertEqual(data.removed[0].route.app, "/usr/bin/a24")
        self.assertTrue(routes.forget_route(data, "wlan0", "/usr/bin/a24"))
        self.assertFalse(routes.forget_route(data, "wlan0", "/usr/bin/a24"))
        self.assertEqual(len(data.removed), 19)

    def test_restore_brings_back_the_options(self):
        data = routes.Data()
        routes.save_route(data, route(dns="1.1.1.1", restore=False, running_choice="adopt", network="mist"))
        routes.remove_route(data, "wlan0", "/usr/bin/firefox")
        self.assertEqual(data.routes, [])
        back = routes.restore_removed(data, "wlan0", "/usr/bin/firefox")
        self.assertEqual((back.dns, back.restore, back.running_choice, back.network), ("1.1.1.1", False, "adopt", "mist"))
        self.assertEqual(data.removed, [])
        self.assertIsNone(routes.restore_removed(data, "wlan0", "/usr/bin/firefox"))

    def test_saving_a_route_clears_its_removed_entry(self):
        data = routes.Data()
        routes.save_route(data, route())
        routes.remove_route(data, "wlan0", "/usr/bin/firefox")
        routes.save_route(data, route())
        self.assertEqual((len(data.routes), len(data.removed)), (1, 0))

    def test_notice_ids_only_go_up_even_after_the_ring_is_trimmed(self):
        data = routes.Data()
        ids = [routes.add_notice(data, f"n{n}").id for n in range(14)]
        self.assertEqual(ids, list(range(1, 15)))
        self.assertEqual([n.id for n in data.notices], list(range(5, 15)))
        with tempfile.TemporaryDirectory() as d:
            store = routes.Store(Path(d, "r.json"), history_path=Path(d, "x"))
            store.edit(lambda data: [routes.add_notice(data, "a"), routes.add_notice(data, "b")])
            data = store.read()
            data.notices.clear()                      # even with an empty ring the next id continues
            store.edit(lambda d2: None)
            self.assertEqual(store.edit(lambda d2: routes.add_notice(d2, "c").id), 3)

    def test_undo_must_be_an_op_with_args(self):
        raw = {"notices": [{"id": 1, "text": "a", "undo": {"op": "restore_route", "args": {"x": 1}}},
                           {"id": 2, "text": "b", "undo": {"op": 5}}]}
        data = routes.data_from_dict(raw)
        self.assertEqual([n.undo for n in data.notices], [{"op": "restore_route", "args": {"x": 1}}, None])

    def test_remembering_a_lane_reports_only_changes(self):
        data = routes.Data()
        self.assertTrue(routes.remember_lane(data, "wlan0", "wifi", "mist", "mist"))
        self.assertFalse(routes.remember_lane(data, "wlan0", "wifi", "mist", "mist"))
        self.assertTrue(routes.remember_lane(data, "wlan0", "wifi", "other", "other"))

    def test_the_file_survives_a_round_trip(self):
        with tempfile.TemporaryDirectory() as d:
            store = routes.Store(Path(d, "r.json"), history_path=Path(d, "x"))

            def fill(data):
                routes.save_route(data, route(network="mist", limit={"down": 10.0, "up": None}))
                routes.remove_route(data, "wlan0", "/usr/bin/firefox", now=5)
                routes.save_route(data, route(app="/usr/bin/vlc", iface="eth0"))
                routes.add_notice(data, "hi", {"op": "restore_route", "args": {}})
                routes.remember_lane(data, "eth0", "ethernet", None, "eth0")
                data.settings["route_on_start"] = True
            store.edit(fill)
            again = routes.data_to_dict(store.read())
            self.assertEqual(again, routes.data_to_dict(routes.data_from_dict(again)))
            self.assertEqual((again["recently_removed"][0]["removed_at"], again["settings"]["route_on_start"]), (5, True))


if __name__ == "__main__":
    unittest.main()
