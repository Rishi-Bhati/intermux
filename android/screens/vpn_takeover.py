#!/usr/bin/env python3
"""InterMux never ends another VPN unless the user asks: proved with two real VPN apps.

    android/screens/vpn_takeover.py --apk app-debug.apk --second app-second.apk

The second VPN app is InterMux again, built with another id (-Pintermux.secondApp=true, never shipped).
Whose VPN is up comes from Android (`dumpsys connectivity`), not from InterMux.
A crash of InterMux always fails the run; the other checks fail it with --strict.
Needs an emulator you can throw away with adb root, Android 11 or later: Android 10 does not tell an
app whose VPN it sees, and the twins use the same address.
"""
import argparse
import os
import re
import sys
import time

import screens as s
from screens import has, step, wait_for

ONE = s.PKG
TWO = ONE + ".second"
QUIET = 6   # seconds in which an unwanted takeover would have happened


def use(pkg):
    """The app that every helper of screens.py drives from now on."""
    s.PKG = pkg


def uid(pkg):
    m = re.search(rf"^package:{re.escape(pkg)} uid:(\d+)", s.sh("pm list packages -U"), re.M)
    return int(m.group(1)) if m else -1


def vpn_owner():
    """The app whose VPN Android has connected: ONE, TWO, a uid, or None."""
    for line in s.sh("dumpsys connectivity").splitlines():
        if "NetworkAgentInfo" in line and re.search(r"Transports: \S*VPN", line):
            m = re.search(r"OwnerUid: (\d+)", line)
            owner = int(m.group(1)) if m else -1
            return {uid(ONE): ONE, uid(TWO): TWO}.get(owner, owner)
    return None


def engine(pkg):
    use(pkg)
    return s.snapshot().get("engine") or {}


def owner_is(pkg, text, seconds=30):
    ok = wait_for(lambda: vpn_owner() == pkg, seconds, 1)
    return s.run.check(ok, text + ("" if ok else f" (Android says {vpn_owner()})"))


def stays_with(pkg, text):
    """The VPN stays with this app the whole time, and the app says so too."""
    end = time.monotonic() + QUIET
    while time.monotonic() < end:
        owner = vpn_owner()
        if owner != pkg:
            return s.run.check(False, f"{text}: Android says {owner}")
        time.sleep(0.5)
    return s.run.check(engine(pkg).get("vpn_active"), text)


def cold_start(pkg):
    use(pkg)
    s.sh(f"am force-stop {pkg}")
    s.start()
    if not s.see("Network routes", 30):
        raise s.Missing("InterMux does not open")


def pid(pkg):
    return s.sh(f"pidof {pkg}").strip()


@step("the permission is asked without a side effect")
def permission():
    for pkg in (ONE, TWO):
        use(pkg)
        s.start()
        s.run.check(wait_for(lambda: engine(pkg).get("networks_known"), 40), f"{pkg} runs")
        s.run.check(engine(pkg).get("needs_setup") is True, "it needs the permission")
        s.sh(f"appops set {pkg} ACTIVATE_VPN allow")
        s.run.check(engine(pkg).get("needs_setup") is False, "it sees that the permission was given")
        s.sh(f"pm grant {pkg} android.permission.POST_NOTIFICATIONS")
    s.wait_networks()
    names = {a["package"]: a["name"] for a in s.op("apps").get("result") or []}
    s.device.apps = [(p, names[p]) for p in s.WANTED_APPS if p in names][:2]
    # The second app has a saved route from an earlier day, and its process is gone.
    use(TWO)
    s.adopt([(s.app(1)[0], s.device.mobile)])
    owner_is(TWO, "the second app's VPN was up before")
    s.sh(f"am force-stop {TWO}")
    use(ONE)
    s.adopt([(s.app(0)[0], s.device.mobile)])
    owner_is(ONE, "the first app routes and its VPN is up")


@step("opening the second app leaves the first one's VPN alone")
def open_second():
    cold_start(TWO)
    s.run.check(wait_for(lambda: engine(TWO).get("networks_known"), 30), "the second app runs")
    stays_with(ONE, "the first VPN stays up while the second app starts with a saved route")
    s.run.check(engine(TWO).get("other_vpn") is True, "the second app knows that another VPN is on")
    use(TWO)
    s.expect("second-routes", ["Another VPN is on", has("Android runs one VPN at a time"), "Waiting: VPN is off"])
    s.check_vpn("Another VPN is on", "Turn on")
    s.shot("second-settings")
    stays_with(ONE, "the first VPN stays up after the second app's Settings")


@step("its widgets, a reboot and a network that comes back")
def quiet_starts():
    use(TWO)
    s.stage("boards")
    s.run.check(s.see("Another VPN is on", 15), "its widget says that another VPN is on")
    s.shot("second-widgets")
    s.sh(f"am force-stop {TWO}")
    s.redraw_widgets()
    stays_with(ONE, "the first VPN stays up when the second app's widgets are drawn")
    s.sh(f"am force-stop {TWO}")
    s.sh(f"am broadcast -a android.intent.action.BOOT_COMPLETED --include-stopped-packages -n {TWO}/{s.CLS}.vpn.BootReceiver")
    s.run.check(wait_for(lambda: pid(TWO), 15), "the second app starts after a reboot")
    stays_with(ONE, "the first VPN stays up after the second app's start at boot")
    s.run.check(engine(TWO).get("vpn_reason") == "other_vpn", f"the second app says why it is off: {engine(TWO).get('vpn_message')}")
    s.sh("svc data disable")
    wait_for(lambda: engine(TWO) and s.routes().get(s.app(1)[0], ("", ""))[1] == "waiting", 40)
    s.sh("svc data enable")
    s.run.check(s.wait_networks(), "mobile data is back")
    stays_with(ONE, "the first VPN stays up when a network of the second app comes back")


@step("Turn on in the second app takes over")
def take_over():
    before = pid(ONE)
    use(TWO)
    s.start()
    s.turn_on()
    owner_is(TWO, "Android gave the VPN to the second app")
    s.run.check(wait_for(lambda: engine(ONE).get("other_vpn") and not engine(ONE).get("vpn_active"), 15), "the first app knows that another VPN is on")
    s.run.check("took over" in (engine(ONE).get("vpn_message") or ""), f"and says what happened: {engine(ONE).get('vpn_message')}")
    use(ONE)
    s.go_routes()
    s.expect("first-taken-over", ["Another VPN is on", "Waiting: VPN is off"])
    stays_with(TWO, "opening the first app does not take the VPN back")
    s.run.check(before and pid(ONE) == before, "the first app was not restarted")


@step("the second app is turned off")
def other_gone():
    before = pid(ONE)
    use(TWO)
    s.go_settings()
    s.scroll_to("InterMux VPN")
    s.tap("Turn off")
    owner_is(None, "no VPN is connected")
    s.run.check(wait_for(lambda: engine(ONE).get("other_vpn") is False, 15), "the first app sees that the other VPN is gone")
    use(ONE)
    s.go_routes()
    nodes = s.expect("first-other-gone", ["InterMux's VPN is off", has("use the default network until it is back on"), "Turn on"])
    s.run.check(not s.find(has("nother VPN"), nodes), "it no longer mentions another VPN")
    s.run.check(before and pid(ONE) == before, "without a restart")
    time.sleep(QUIET)
    s.run.check(vpn_owner() is None, "it stays off until the user turns it on")
    s.turn_on()
    owner_is(ONE, "Turn on brings the first VPN back")


@step("Always-on, then Forget, in Android's settings")
def always_on_and_forget():
    """Android gives and takes the permission here without the consent dialog."""
    s.sh(f"am force-stop {TWO}")
    s.adb("uninstall", TWO)
    use(ONE)
    s.sh(f"appops set {ONE} ACTIVATE_VPN ignore")
    s.run.check(engine(ONE).get("needs_setup") is True, "without the permission InterMux asks for it")
    s.sh("am start -W -a android.settings.VPN_SETTINGS -f 0x10008000")
    gear = s.see(re.compile(r"^Settings$"), 15, pkg="com.android.settings")
    s.shot("android-vpn-settings", layout=False)
    if not gear:
        raise s.Missing("Android's VPN page has no settings button for InterMux")
    s.touch(gear.x, gear.y)
    s.tap("Always-on VPN")
    s.run.check(wait_for(lambda: engine(ONE).get("needs_setup") is False, 15), "Always-on gives the permission")
    owner_is(ONE, "Android starts InterMux's VPN for Always-on")
    s.shot("android-always-on", layout=False)
    s.tap("Always-on VPN")
    time.sleep(1)
    s.tap(re.compile(r"^Forget VPN$"))
    s.tap(re.compile(r"^Forget$"))
    s.run.check(wait_for(lambda: engine(ONE).get("needs_setup") is True, 15), "Forget takes the permission away, and InterMux sees it")
    owner_is(None, "the VPN is down")
    s.go_routes()
    nodes = s.expect("first-forgotten", ["InterMux's VPN is off", has("needs your permission"), "Allow"])
    s.run.check(not s.find(has("nother VPN"), nodes), "it does not blame another VPN")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--apk", required=True)
    p.add_argument("--second", required=True)
    p.add_argument("--out", default="screens-out")
    p.add_argument("--minutes", type=float, default=15)
    p.add_argument("--strict", action="store_true", help="fail when any check is not met")
    a = p.parse_args()
    s.device = s.Device()
    s.run = s.Run(a.out, "Two VPN apps", a.minutes)
    try:
        s.prepare(a.apk)
        use(TWO)
        out = s.adb("install", "-r", a.second, timeout=180)
        if "Success" not in out:
            raise SystemExit(f"the second app does not install: {out}")
        s.sh(f"appwidget grantbind --package {TWO} --user 0")
        for part in (permission, open_second, quiet_starts, take_over, other_gone, always_on_and_forget):
            part()
    finally:
        s.run.step_name = "end"
        for pkg in (ONE, TWO):
            use(pkg)
            s.run.crash_check()
        with open(os.path.join(a.out, "logcat.txt"), "w", encoding="utf-8") as f:
            f.write(s.adb("logcat", "-d"))
        with open(os.path.join(a.out, "connectivity.txt"), "w", encoding="utf-8") as f:
            f.write(s.sh("dumpsys connectivity"))
        text = s.run.write()
        if os.environ.get("GITHUB_STEP_SUMMARY"):
            with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
                f.write(text + "\n")
    missed = [r for r in s.run.rows if not r[1]]
    print(f"\n{len(s.run.rows) - len(missed)} of {len(s.run.rows)} checks met")
    for where, _, t in missed:
        print(f"  not met: {where}: {t}")
    if s.run.crashes:
        sys.exit("InterMux crashed")
    if missed and a.strict:
        sys.exit("some checks are not met")


if __name__ == "__main__":
    main()
