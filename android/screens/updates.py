#!/usr/bin/env python3
"""Shows the update notice of InterMux on an emulator and saves a picture of each screen.

    android/screens/updates.py --apk app-debug.apk

In both looks, light and dark: the notice on Routes, its sheet, and Settings > Updates. Then it uses
them: Check now without a network, both switches, Skip this version, and Open release page. A saved
answer that offers 9.9.9 stands in for GitHub, so nothing depends on what is published.

Needs a debug APK and an emulator you can throw away. Pictures and report.md land in ./updates-out. A
crash or a missing screen fails the run with --strict; without it, only a crash does.
"""
import argparse
import json
import os
import re
import subprocess
import sys
import time
import xml.etree.ElementTree as ET
from xml.sax.saxutils import escape

PKG = "io.github.rishibhati.intermux"
HERE = os.path.dirname(os.path.abspath(__file__))
GOLDEN = os.path.join(HERE, "../../windows/engine/internal/droid/testdata/snapshot.golden.json")
OUT = "updates-out"
VERSION = "9.9.9"
report = []


def adb(*args, data=None, timeout=60):
    try:
        return subprocess.run(["adb", *args], input=data, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=timeout).stdout
    except subprocess.TimeoutExpired:
        return b""


def sh(command, data=None):
    return adb("shell", command, data=data).decode("utf-8", "replace").replace("\r", "")


def put(path, text):
    """Writes a file of the app; the debug APK allows run-as."""
    sh(f"run-as {PKG} sh -c 'mkdir -p files shared_prefs; cat > {path}'", data=text.encode("utf-8"))


def note(ok, what):
    report.append((ok, what))
    print(("PASS  " if ok else "MISS  ") + what, flush=True)
    if not ok:
        print(f"::warning::{what}")
    return ok


class Node:
    def __init__(self, e):
        self.text = e.get("text") or e.get("content-desc") or ""
        self.checked = e.get("checked") == "true"
        self.clickable = e.get("clickable") == "true"
        self.box = [int(x) for x in re.findall(r"-?\d+", e.get("bounds") or "")] or [0, 0, 0, 0]
        self.x, self.y = (self.box[0] + self.box[2]) // 2, (self.box[1] + self.box[3]) // 2


def dump():
    for _ in range(4):
        out = sh("rm -f /data/local/tmp/u.xml; uiautomator dump /data/local/tmp/u.xml > /dev/null 2>&1; cat /data/local/tmp/u.xml")
        try:
            nodes = [Node(e) for e in ET.fromstring(out[out.index("<?xml"):].strip().encode("utf-8")).iter("node")]
        except (ValueError, ET.ParseError):
            time.sleep(0.5)
            continue
        stuck = any("isn't responding" in n.text for n in nodes)
        wait = next((n for n in nodes if n.text == "Wait"), None)
        if stuck and wait:   # a slow emulator says this about its own apps
            sh(f"input tap {wait.x} {wait.y}")
            continue
        return nodes
    return []


def find(words):
    """The node with exactly these words, or that has them somewhere when they start with "~"."""
    part = words.removeprefix("~")
    hits = [n for n in dump() if (part in n.text if words != part else n.text == part) and n.box[3] > n.box[1]]
    return next((n for n in hits if n.clickable), hits[0] if hits else None)


def see(words, seconds=20):
    end = time.monotonic() + seconds
    while True:
        node = find(words)
        if node or time.monotonic() > end:
            return node
        time.sleep(0.5)


def tap(words, seconds=15):
    node = see(words, seconds)
    if node:
        # As long as a finger stays down; a redraw in between must not lose the tap.
        sh(f"input swipe {node.x} {node.y} {node.x} {node.y} 150")
        time.sleep(1)
    else:
        note(False, f'{mode}: nothing to tap that says "{words}"')
    return node


def scroll_to(words):
    """Brings it well above the bottom bar."""
    size = re.search(r"cur=(\d+)x(\d+)", sh("dumpsys window displays"))
    w, h = (int(size[1]), int(size[2])) if size else (1080, 2400)
    for _ in range(16):
        node = find(words)
        if node and node.y < h * 0.8:
            return node
        sh(f"input swipe {w // 2} {int(h * .68)} {w // 2} {int(h * .38)} 800")
        time.sleep(0.5)
    note(False, f'{mode}: "{words}" is not on the page')
    return None


def shot(name):
    png = adb("exec-out", "screencap", "-p")
    with open(f"{OUT}/{mode}-{name}.png", "wb") as f:
        f.write(png)
    note(png.startswith(b"\x89PNG"), f"{mode}: picture {name}")


def expect(*words):
    for w in words:
        note(see(w, 10) is not None, f'{mode}: "{w}"')


def prefs():
    return sh(f"run-as {PKG} cat shared_prefs/updates.xml")


def saved(words):
    """The setting reaches the disk a moment after the tap."""
    for _ in range(10):
        if words in prefs():
            return True
        time.sleep(0.5)
    return False


def start(look):
    """The app as a user finds it five minutes after a check that found VERSION."""
    sh(f"am force-stop {PKG}")
    now = int(time.time())
    manifest = json.dumps({"schema": 1, "channels": {"stable": {
        "version": VERSION,
        "notes_url": f"https://github.com/Rishi-Bhati/intermux/releases/tag/v{VERSION}",
        "summary": "Update notices on Linux, Windows and Android, and fixes for moving running apps.",
        "platforms": {"android": {}},
    }}})
    put("shared_prefs/updates.xml", f"""<?xml version='1.0' encoding='utf-8' standalone='yes' ?>
<map>
    <boolean name="check_on_open" value="true" />
    <long name="last_try" value="{now - 300}" />
    <long name="last_check" value="{now - 300}" />
    <string name="manifest">{escape(manifest)}</string>
</map>""")
    put("shared_prefs/ui.xml", f"""<?xml version='1.0' encoding='utf-8' standalone='yes' ?>
<map>
    <string name="look">{look}</string>
</map>""")
    sh(f"am start -W -n {PKG}/.ui.MainActivity")


def pictures(look):
    start(look)
    expect(f"InterMux {VERSION} is available.", "Update…")
    shot("1-notice")
    tap("Update…")
    expect("Update InterMux", "~Download the new APK", "Open release page", "Skip this version")
    shot("2-sheet")
    sh("input keyevent KEYCODE_BACK")
    time.sleep(1)
    tap("Settings")
    scroll_to("Include beta versions")
    expect(f"InterMux {VERSION} is available", "~Last checked", "Check now", "Check for updates when InterMux opens")
    shot("3-settings")


def use():
    """From Settings > Updates, where `pictures` ends."""
    sh("svc wifi disable; svc data disable")
    time.sleep(3)
    # Without a network the answer comes at once; the page must stay where it is.
    for _ in range(4):
        tap("Check now")
        expect("~Could not check just now")
    shot("4-check-failed")
    sh("svc wifi enable; svc data enable")
    tap("Include beta versions")
    note(saved('name="include_beta" value='), f"{mode}: the beta switch is saved")
    lost = 0
    for on in ("false", "true") * 8:
        tap("Check for updates when InterMux opens")
        lost += not saved(f'name="check_on_open" value="{on}"')
    note(lost == 0, f"{mode}: the switch for the check follows each of 16 taps ({lost} did not)")
    tap("Update…")
    tap("Skip this version")
    note(saved(f'name="skipped">{VERSION}<'), f"{mode}: the skipped version is saved")
    expect("~You skipped this version.")
    shot("5-skipped")
    sh(f"am force-stop {PKG}; am start -W -n {PKG}/.ui.MainActivity")
    note(see("Network routes") is not None and find(f"InterMux {VERSION} is available.") is None, f"{mode}: a skipped version is not announced")
    sh("logcat -c -b main,system")
    tap("Settings")
    scroll_to("Include beta versions")
    tap("Update…")
    tap("Open release page")
    time.sleep(3)
    opened = [line for line in adb("logcat", "-d", "-s", "ActivityTaskManager").decode("utf-8", "replace").splitlines() if "android.intent.action.VIEW" in line]
    note(any("https://github.com" in line for line in opened), f"{mode}: Open release page asks for a browser ({opened[-1][-160:] if opened else 'nothing started'})")


def main():
    global mode
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--apk", required=True)
    p.add_argument("--strict", action="store_true", help="fail when anything is missing")
    args = p.parse_args()
    os.makedirs(OUT, exist_ok=True)
    adb("wait-for-device")
    sh("svc power stayon true; wm dismiss-keyguard; settings put secure immersive_mode_confirmations confirmed")
    out = adb("install", "-r", args.apk, timeout=180).decode("utf-8", "replace")
    if "Success" not in out:
        sys.exit(f"the APK does not install: {out}")
    sh(f"pm grant {PKG} android.permission.POST_NOTIFICATIONS")
    with open(GOLDEN, encoding="utf-8") as f:
        snap = json.load(f)
    snap["notices"] = []   # a message goes before the update notice
    snap["engine"]["vpn_active"] = True
    put("files/ui-fixture.json", json.dumps(snap))
    adb("logcat", "-c")
    crashes = ""
    try:
        for look in ("intermux", "material"):
            for shade in ("light", "dark"):
                mode = f"{look}-{shade}"
                sh(f"cmd uimode night {'yes' if shade == 'dark' else 'no'}")
                time.sleep(1)
                pictures(look)
                if shade == "dark":
                    use()
                crashes += sh(f"logcat -d -b crash | grep -A12 'Process: {PKG}'")
    finally:
        rebuilt = [line for line in sh("logcat -d -b events").splitlines() if "wm_relaunch" in line and PKG in line]
        print("Android rebuilt the screen: " + ("; ".join(rebuilt) or "never"))
        bad = sum(not ok for ok, _ in report)
        text = f"# Update notices: {len(report) - bad} of {len(report)} as expected\n\n" + "".join(f"- {'ok' if ok else '**MISSING**'}: {what}\n" for ok, what in report)
        if crashes:
            text += f"\n## InterMux crashed\n\n```\n{crashes}\n```\n"
        with open(f"{OUT}/report.md", "w", encoding="utf-8") as f:
            f.write(text)
        if os.environ.get("GITHUB_STEP_SUMMARY"):
            with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
                f.write(text)
    if crashes:
        sys.exit("InterMux crashed:\n" + crashes)
    if bad and args.strict:
        sys.exit(f"{bad} checks were not met")


mode = "setup"
if __name__ == "__main__":
    main()
