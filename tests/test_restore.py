"""What the watcher decides about saved routes: pure functions with injected lookups."""
from __future__ import annotations

import unittest

from intermux import restore, state
from intermux.restore import ACTIVE, PAUSED, REMOVE, RETARGET, Link, NewProc, Plan, plan_lane
from intermux.system import wifi


def links(**named):
    return {name: Link(name, *value) for name, value in named.items()}


class PlanTests(unittest.TestCase):
    def plan(self, ls, **kw):
        kw.setdefault("iface", "wlan0")
        kw.setdefault("network", "mist")
        kw.setdefault("restore", True)
        kw.setdefault("auto_restore", True)
        return plan_lane(links=ls, **kw)

    def test_the_same_interface_on_the_same_network_is_active(self):
        self.assertEqual(self.plan(links(wlan0=(True, "mist"))), Plan(ACTIVE, "wlan0"))

    def test_a_route_without_a_network_name_takes_any_name_and_an_unreadable_name_counts(self):
        self.assertEqual(self.plan(links(wlan0=(True, "other")), network=None).kind, ACTIVE)
        self.assertEqual(self.plan(links(wlan0=(True, None))).kind, ACTIVE)

    def test_interface_gone_and_restore_on_pauses(self):
        self.assertEqual(self.plan({}), Plan(PAUSED, None, False))
        self.assertEqual(self.plan(links(wlan0=(False, None))), Plan(PAUSED, None, False))

    def test_interface_gone_and_restore_off_removes(self):
        self.assertEqual(self.plan({}, auto_restore=False).kind, REMOVE)
        self.assertEqual(self.plan({}, restore=False).kind, REMOVE)

    def test_the_same_ssid_on_a_renamed_interface_retargets_when_restoring(self):
        ls = links(wlp3s0=(True, "mist"), eth0=(True, None))
        self.assertEqual(self.plan(ls), Plan(RETARGET, "wlp3s0"))

    def test_a_renamed_interface_is_ignored_when_restoring_is_off(self):
        self.assertEqual(self.plan(links(wlp3s0=(True, "mist")), auto_restore=False).kind, REMOVE)
        self.assertEqual(self.plan(links(wlp3s0=(True, "mist")), restore=False).kind, REMOVE)

    def test_another_adapter_on_a_different_network_never_takes_the_route(self):
        self.assertEqual(self.plan(links(wlp3s0=(True, "cafe"))).kind, PAUSED)
        self.assertEqual(self.plan(links(wlp3s0=(False, "mist"))).kind, PAUSED)

    def test_no_network_name_means_no_retarget(self):
        self.assertEqual(self.plan(links(wlp3s0=(True, "mist")), network=None).kind, PAUSED)

    def test_the_interface_up_on_another_network_blocks_at_once(self):
        plan = self.plan(links(wlan0=(True, "cafe")))
        self.assertEqual((plan.kind, plan.leak_risk), (PAUSED, True))
        plan = self.plan(links(wlan0=(True, "cafe")), auto_restore=False)
        self.assertEqual((plan.kind, plan.leak_risk), (REMOVE, True))

    def test_the_interface_it_moved_to_leaving_the_network_blocks_at_once(self):
        ls = links(wlan0=(False, None), wlp3s0=(True, "cafe"))
        plan = self.plan(ls, egress="wlp3s0")
        self.assertEqual((plan.kind, plan.leak_risk), (PAUSED, True))
        self.assertFalse(self.plan(ls).leak_risk)

    def test_the_home_interface_wins_over_a_renamed_one(self):
        ls = links(wlan0=(True, "mist"), wlp3s0=(True, "mist"))
        self.assertEqual(self.plan(ls).dev, "wlan0")

    def test_the_first_renamed_interface_by_name_is_chosen(self):
        ls = links(wlp9s0=(True, "mist"), wlp3s0=(True, "mist"))
        self.assertEqual(self.plan(ls).dev, "wlp3s0")


class GraceTests(unittest.TestCase):
    def test_a_flap_shorter_than_the_grace_time_does_nothing(self):
        seen = {}
        paused = Plan(PAUSED)
        first = restore.track(seen, "lane", paused, 100.0)
        self.assertFalse(restore.settled(paused, first, 100.0))
        first = restore.track(seen, "lane", paused, 100.9)
        self.assertFalse(restore.settled(paused, first, 100.9))
        self.assertIsNone(restore.track(seen, "lane", Plan(ACTIVE, "wlan0"), 101.0))      # it came back
        self.assertEqual(seen, {})

    def test_gone_for_the_grace_time_is_settled(self):
        seen = {}
        restore.track(seen, "lane", Plan(REMOVE), 100.0)
        first = restore.track(seen, "lane", Plan(REMOVE), 102.0)
        self.assertEqual(first, 100.0)
        self.assertTrue(restore.settled(Plan(REMOVE), first, 102.0))

    def test_active_and_leak_risk_never_wait(self):
        self.assertTrue(restore.settled(Plan(ACTIVE, "wlan0"), None, 0.0))
        self.assertTrue(restore.settled(Plan(PAUSED, leak_risk=True), 99.9, 100.0))


class StartTargetTests(unittest.TestCase):
    def saved(self, **kw):
        defaults = dict(uid=1000, iface="wlan0", app="/usr/bin/firefox", restore=True, network=None)
        return state.SavedRoute(**{**defaults, **kw})

    def run_targets(self, procs, saved, settings=None, ls=None, names=("firefox",)):
        return restore.start_targets(procs, saved, {1000: True} if settings is None else settings,
                                     ls if ls is not None else links(wlan0=(True, None)), lambda app: names)

    def test_a_new_process_of_the_saved_app_is_matched_by_name_or_executable(self):
        by_name = NewProc(10, 1000, "", "firefox")
        by_exe = NewProc(11, 1000, "/usr/bin/firefox", "wrapper")
        other = NewProc(12, 1000, "/usr/bin/vlc", "vlc")
        self.assertEqual(self.run_targets([other, by_name], [self.saved()]), [(1000, "wlan0", "/usr/bin/firefox")])
        self.assertEqual(self.run_targets([by_exe], [self.saved()], names=("nope",)), [(1000, "wlan0", "/usr/bin/firefox")])
        self.assertEqual(self.run_targets([other], [self.saved()]), [])

    def test_only_when_the_user_turned_it_on_and_restore_is_set(self):
        proc = NewProc(10, 1000, "", "firefox")
        self.assertEqual(self.run_targets([proc], [self.saved()], settings={1000: False}), [])
        self.assertEqual(self.run_targets([proc], [self.saved()], settings={}), [])
        self.assertEqual(self.run_targets([proc], [self.saved(restore=False)]), [])

    def test_never_another_users_process(self):
        self.assertEqual(self.run_targets([NewProc(10, 2000, "", "firefox")], [self.saved()], settings={1000: True, 2000: True}), [])
        both = [self.saved(), self.saved(uid=2000)]
        found = self.run_targets([NewProc(10, 2000, "", "firefox")], both, settings={1000: True, 2000: True})
        self.assertEqual(found, [(2000, "wlan0", "/usr/bin/firefox")])

    def test_the_lane_has_to_be_usable_and_on_the_right_network(self):
        proc = NewProc(10, 1000, "", "firefox")
        self.assertEqual(self.run_targets([proc], [self.saved()], ls=links(wlan0=(False, None))), [])
        self.assertEqual(self.run_targets([proc], [self.saved()], ls={}), [])
        self.assertEqual(self.run_targets([proc], [self.saved(network="mist")], ls=links(wlan0=(True, "cafe"))), [])
        self.assertEqual(len(self.run_targets([proc], [self.saved(network="mist")], ls=links(wlan0=(True, "mist")))), 1)

    def test_an_app_saved_on_two_lanes_goes_to_the_first(self):
        saved = [self.saved(iface="wlan0"), self.saved(iface="eth0")]
        found = self.run_targets([NewProc(10, 1000, "", "firefox")], saved, ls=links(wlan0=(True, None), eth0=(True, None)))
        self.assertEqual(found, [(1000, "wlan0", "/usr/bin/firefox")])

    def test_symlinked_executables_compare_after_resolving(self):
        proc = NewProc(10, 1000, "/usr/lib/firefox/firefox", "x")
        found = restore.start_targets([proc], [self.saved()], {1000: True}, links(wlan0=(True, None)),
                                      lambda app: ("zzz",), lambda app: "/usr/lib/firefox/firefox")
        self.assertEqual(len(found), 1)


class WifiParseTests(unittest.TestCase):
    def test_iw_dev(self):
        text = ("phy#0\n\tInterface wlp3s0\n\t\tifindex 3\n\t\ttype managed\n\t\tssid mist cafe\n"
                "\tInterface p2p-dev-wlp3s0\n\t\ttype P2P-device\n")
        self.assertEqual(wifi.parse_iw_dev(text), {"wlp3s0": "mist cafe"})

    def test_nmcli(self):
        text = "wlp3s0:wifi:connected:mist\\:5G\nenp2s0:ethernet:connected:Wired\nwlan1:wifi:disconnected:--\nlo:loopback:unmanaged:\n"
        self.assertEqual(wifi.parse_nmcli_devices(text), {"wlp3s0": "mist:5G"})

    def test_names_are_cleaned(self):
        self.assertIsNone(wifi.clean_ssid("  "))
        self.assertIsNone(wifi.clean_ssid("a\x00b"))
        self.assertIsNone(wifi.clean_ssid("x" * 200))
        self.assertEqual(wifi.clean_ssid(" mist "), "mist")


if __name__ == "__main__":
    unittest.main()
