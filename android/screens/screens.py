#!/usr/bin/env python3
"""Goes through InterMux on an emulator, checks what is on the screen, and saves a picture of each step.

    android/screens/screens.py --apk app-debug.apk --look intermux|material --device phone|tablet --part app|widgets|modes

Needs a debug APK (it has the test helpers in `src/debug`) and an emulator you can throw away with
adb root (google_apis image). Everything lands in ./screens-out: numbered pictures, report.md, the
log. The report also goes to the job summary on GitHub.

The words on the screen come from `uiautomator dump`, what is cut off from LayoutCheck in the debug
APK, and what the routes are from the engine's snapshot. A crash of InterMux always fails the run;
the other checks fail it with --strict.
"""
import argparse
import copy
import json
import os
import re
import subprocess
import sys
import time
import traceback
import xml.etree.ElementTree as ET

PKG = "io.github.rishibhati.intermux"
CLS = PKG              # the classes keep this name in the second test app, which has another id
EXTRA = CLS + ".extra."
HERE = os.path.dirname(os.path.abspath(__file__))
GOLDEN = os.path.join(HERE, "../../windows/engine/internal/droid/testdata/snapshot.golden.json")
PORTAL = "https://reportary.onrender.com/"

# Launcher apps that are on Google's emulator images; the first ones found are routed.
WANTED_APPS = [
    "com.google.android.deskclock", "com.android.chrome", "com.google.android.calendar",
    "com.google.android.contacts", "com.android.camera2", "com.google.android.apps.maps",
    "com.google.android.youtube", "com.google.android.apps.photos", "com.android.settings",
    "com.google.android.apps.messaging", "com.google.android.dialer", "com.google.android.gm",
    "com.google.android.apps.docs",
]


# ---- adb ---------------------------------------------------------------------------------------

def adb(*args, timeout=60, data=None, binary=False):
    """Runs adb and returns its output; an empty one when it failed or hung (each use checks the effect)."""
    try:
        done = subprocess.run(["adb", *args], input=data, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=timeout)
    except subprocess.TimeoutExpired:
        print(f"      adb {' '.join(args)[:80]} took over {timeout} s")
        return b"" if binary else ""
    return done.stdout if binary else done.stdout.decode("utf-8", "replace").replace("\r", "")


def sh(command, **kw):
    return adb("shell", command, **kw)


def wait_for(what, seconds=20, every=0.5):
    """Calls `what` until it returns something true; returns that, or None when the time is up."""
    end = time.monotonic() + seconds
    while True:
        got = what()
        if got:
            return got
        if time.monotonic() >= end:
            return None
        time.sleep(every)


def broadcast(args):
    """One request to the debug-only receiver; the parsed reply, or {}."""
    out = sh(f"am broadcast -n {PKG}/{CLS}.debug.DebugOpReceiver {args}")
    m = re.search(r'^Broadcast completed: result=-?\d+, data="(.*)"\s*$', out, re.M)
    try:
        return json.loads(m.group(1)) if m else {}
    except ValueError:
        return {}


def op(name, **args):
    request = json.dumps({"op": name, "args": args})
    return broadcast("--es request '" + request.replace("'", "'\\''") + "'")


def snapshot():
    return op("snapshot").get("result") or {}


# ---- the screen --------------------------------------------------------------------------------

class Node:
    def __init__(self, e):
        self.text = e.get("text") or ""
        self.desc = e.get("content-desc") or ""
        self.id = e.get("resource-id") or ""
        self.pkg = e.get("package") or ""
        self.enabled = e.get("enabled") == "true"
        self.checked = e.get("checked") == "true"
        self.clickable = e.get("clickable") == "true"
        n = [int(x) for x in re.findall(r"-?\d+", e.get("bounds") or "")] or [0, 0, 0, 0]
        self.left, self.top, self.right, self.bottom = n
        self.children = [Node(c) for c in e if c.tag == "node"]

    x = property(lambda s: (s.left + s.right) // 2)
    y = property(lambda s: (s.top + s.bottom) // 2)
    width = property(lambda s: s.right - s.left)
    height = property(lambda s: s.bottom - s.top)

    def all(self):
        yield self
        for c in self.children:
            yield from c.all()

    def says(self, want):
        """An exact word, or a compiled pattern found anywhere in it."""
        if isinstance(want, re.Pattern):
            return bool(want.search(self.text) or want.search(self.desc))
        return want in (self.text, self.desc)

    def __repr__(self):
        return f"{self.text or self.desc!r} [{self.left},{self.top}][{self.right},{self.bottom}]"


def parse_dump(xml):
    """The nodes of one uiautomator dump, in drawing order."""
    start = xml.find("<?xml")
    if start < 0:
        return []
    try:
        tree = ET.fromstring(xml[start:xml.rindex(">") + 1].encode("utf-8"))
    except (ET.ParseError, ValueError):
        return []
    return [n for top in tree if top.tag == "node" for n in Node(top).all()]


def dump():
    """The window in front as nodes. Answers "… isn't responding" itself: slow emulators show it."""
    for _ in range(4):
        nodes = parse_dump(sh("rm -f /data/local/tmp/ui.xml; uiautomator dump /data/local/tmp/ui.xml > /dev/null 2>&1; cat /data/local/tmp/ui.xml"))
        stuck = next((n for n in nodes if n.pkg == "android" and "isn't responding" in n.text), None)
        if stuck:
            run.note(f"Android said: {stuck.text}")
            button = next((n for n in nodes if n.text in ("Wait", "Close app")), None)
            if button:
                touch(button.x, button.y)
            continue
        if nodes:
            return nodes
        time.sleep(0.5)
    return []


def touch(x, y):
    sh(f"input tap {x} {y}")


def swipe(x1, y1, x2, y2, ms=500):
    sh(f"input swipe {x1} {y1} {x2} {y2} {ms}")


def key(name):
    sh(f"input keyevent KEYCODE_{name}")


def find(want, nodes=None, pkg=None):
    """The node that says it; one that can be tapped before one that cannot."""
    hits = [n for n in (dump() if nodes is None else nodes) if n.says(want) and n.width > 0 and n.height > 0 and (pkg is None or n.pkg == pkg)]
    return next((n for n in hits if n.clickable), hits[0] if hits else None)


def see(want, seconds=20, pkg=None):
    return wait_for(lambda: find(want, pkg=pkg), seconds)


class Missing(Exception):
    """A step cannot go on: what it needs is not on the screen."""


def tap(want, seconds=20, pkg=None):
    n = see(want, seconds, pkg)
    if not n:
        raise Missing(f"nothing to tap that says {show(want)}")
    touch(n.x, n.y)
    return n


def show(want):
    return f"/{want.pattern}/" if isinstance(want, re.Pattern) else f'"{want}"'


def screen_size():
    m = re.findall(r"cur=(\d+)x(\d+)", sh("dumpsys window displays"))
    return (int(m[0][0]), int(m[0][1])) if m else (1080, 2400)


def scroll(down=True, part=0.4):
    """Moves the page by part of the screen, slowly, so it does not fly on."""
    w, h = screen_size()
    a, b = int(h * (0.5 + part / 2)), int(h * (0.5 - part / 2))
    x = int(w * 0.45)
    swipe(x, a if down else b, x, b if down else a, 900)


def words(nodes):
    return [n.text or n.desc for n in nodes if n.text or n.desc]


def to_top():
    last = None
    for _ in range(12):
        now = words(dump())
        if now == last:
            return
        last = now
        w, h = screen_size()
        swipe(int(w * 0.45), int(h * 0.3), int(w * 0.45), int(h * 0.85), 250)


def scroll_to(want, tries=14):
    """Brings it well into the page (not under a bar or a message at the edge) and returns it."""
    _, h = screen_size()
    last = None
    for _ in range(tries):
        nodes = dump()
        n = find(want, nodes)
        if n and n.y < h * 0.82:
            return n
        now = words(nodes)
        if now == last:   # the end of the page
            if n:
                return n
            break
        last = now
        scroll(part=0.3)
    raise Missing(f"{show(want)} is not on the page")


# ---- the report --------------------------------------------------------------------------------

class Run:
    def __init__(self, out, title, minutes):
        self.out, self.title = out, title
        self.rows = []          # (step, ok, text)
        self.notes = []
        self.crashes = []
        self.mode = ""          # goes into the picture names: look and light or dark
        self.step_name = ""
        self.shots = 0
        self.ellipses = {}
        self.end = time.monotonic() + minutes * 60
        self.pid = None
        os.makedirs(out, exist_ok=True)

    def check(self, ok, text):
        self.rows.append((f"{self.mode} {self.step_name}".strip(), bool(ok), text))
        print(f"  {'ok  ' if ok else 'MISS'}  {text}", flush=True)
        return bool(ok)

    def note(self, text):
        self.notes.append((f"{self.mode} {self.step_name}".strip(), text))
        print(f"  note  {text}", flush=True)

    def crash_check(self):
        """InterMux's own crashes in the crash log, each once."""
        log = adb("logcat", "-d", "-b", "crash")
        for block in re.split(r"(?=^.*(?:FATAL EXCEPTION|\*\*\* \*\*\* \*\*\*))", log, flags=re.M):
            if f"Process: {PKG}" in block or f">>> {PKG} <<<" in block:
                if block not in self.crashes:
                    self.crashes.append(block)
                    self.check(False, "InterMux CRASHED: " + " / ".join(block.strip().splitlines()[1:4])[:400])

    def write(self):
        bad = [r for r in self.rows if not r[1]]
        lines = [f"## {self.title}", "", f"{len(self.rows) - len(bad)} of {len(self.rows)} checks met, {self.shots} pictures, {len(self.crashes)} crashes.", ""]
        if bad:
            lines += ["### Not met", ""] + [f"- **{s}**: {t}" for s, _, t in bad] + [""]
        if self.notes:
            lines += ["### Notes", ""] + [f"- {s}: {t}" for s, t in self.notes] + [""]
        if self.ellipses:
            lines += ["<details><summary>Texts that end in … (long names should; look for others)</summary>", ""]
            lines += [f"- {t} ({', '.join(sorted(where))})" for t, where in sorted(self.ellipses.items())] + ["", "</details>", ""]
        lines += ["<details><summary>Checks met</summary>", ""] + [f"- {s}: {t}" for s, ok, t in self.rows if ok] + ["", "</details>", ""]
        text = "\n".join(lines)
        with open(os.path.join(self.out, "report.md"), "w", encoding="utf-8") as f:
            f.write(text)
        return text


run = None      # the Run
device = None   # what the emulator is, set by prepare()


class Device:
    sdk = 0
    tablet = False
    apps = []       # [(package, label)], the ones that get routed
    wifi = mobile = ""
    look = "intermux"


def step(name):
    """Runs a function as one step: a problem in it is reported and the next step goes on."""
    def wrap(f):
        def inner(*args, **kw):
            run.step_name = name
            if time.monotonic() > run.end:
                run.check(False, "not run: the time was up")
                return
            print(f"\n== {run.mode} {name}", flush=True)
            started = time.monotonic()
            try:
                f(*args, **kw)
            except Exception as e:
                run.check(False, f"stopped here: {e}" if isinstance(e, Missing) else f"the script broke: {e!r}")
                if not isinstance(e, Missing):
                    traceback.print_exc()
                shot("stopped", layout=False)
                nodes = dump()
                run.note("on the screen: " + " | ".join(words(nodes))[:700])
                sh("cmd statusbar collapse")
                key("BACK")
            run.crash_check()
            run.write()
            print(f"  ({time.monotonic() - started:.0f} s)", flush=True)
        return inner
    return wrap


def shot(name, layout=True):
    """A picture, and with `layout` a check that no text of InterMux is cut off on it."""
    run.shots += 1
    label = "-".join(x for x in (f"{run.shots:03d}", run.mode.replace(" ", "-"), name) if x)
    png = adb("exec-out", "screencap", "-p", binary=True)
    with open(os.path.join(run.out, label + ".png"), "wb") as f:
        f.write(png)
    if not png.startswith(b"\x89PNG"):
        run.check(False, f"no picture of {name}")
    if layout:
        check_layout(name)


def check_layout(name):
    report = broadcast("--ez layout true")
    if not report.get("texts"):
        run.check(False, f"{name}: no layout report ({str(report)[:80]})")
        return
    bad = [p for p in report["problems"] if p["kind"] != "ellipsis"]
    for p in report["problems"]:
        if p["kind"] == "ellipsis":
            run.ellipses.setdefault(p["text"][:80], set()).add(f"{run.mode} {name}")
    seen = []
    for p in bad:
        line = f"{p['kind']} by {p['by']} px: \"{p['text'][:60]}\" at {p['at']}"
        if line not in seen:
            seen.append(line)
    run.check(not bad, f"{name}: nothing cut off" + (": " + "; ".join(seen[:8]) if bad else f" ({len(report['texts'])} texts)"))


def expect(name, wants, seconds=15, layout=True):
    """Waits until all of it is on the screen, takes the picture, and reports what is missing."""
    have = []

    def there():
        have[:] = dump()
        return all(any(n.says(w) for n in have) for w in wants)
    wait_for(there, seconds)
    shot(name, layout)
    for w in wants:
        run.check(any(n.says(w) for n in have), f"{name}: {show(w)}")
    return have


def has(text):
    """The text somewhere in a longer one."""
    return re.compile(re.escape(text))


# ---- going places ------------------------------------------------------------------------------

def start(extras=""):
    sh(f"am start -W -n {PKG}/{CLS}.ui.MainActivity {extras}")


def go_routes():
    """The routes page, whatever was open: a widget link closes dialogs and Settings."""
    start(f"--es {EXTRA}ACTION none")
    nodes = wait_for(lambda: (lambda d: d if find("Network routes", d) or find("Details", d) else None)(dump()), 25) or []
    if not find("Network routes", nodes):
        key("BACK")
        if not see("Network routes", 15):
            raise Missing("the routes page does not open")
    to_top()


def go_details(app=None, lane=None):
    start((f"--es {EXTRA}APP {app} " if app else "") + (f"--es {EXTRA}LANE {lane}" if lane else ""))
    if not see("Move…" if app else has("Interface traffic"), 20):
        raise Missing("Details does not open")


def go_settings():
    go_routes()
    tap("Settings")
    if not see(has("Manage saved routes"), 15):
        raise Missing("Settings does not open")
    to_top()


def read_page(name, layout=True):
    """Pictures of a whole page, top to bottom, and every word on it."""
    to_top()
    all_words, last = [], None
    for i in range(1, 12):
        nodes = dump()
        now = words(nodes)
        if now == last:
            break
        last = now
        all_words += now
        shot(f"{name}-{i}", layout)
        scroll(part=0.5)
    return all_words


def check_words(name, have, wants):
    for w in wants:
        ok = any(w.search(t) for t in have) if isinstance(w, re.Pattern) else w in have
        run.check(ok, f"{name}: {show(w)}")


def row_value(label):
    """The value on a "label … value" line."""
    nodes = dump()
    for n in nodes:
        if n.text == label:
            right = [m for m in nodes if m.text and m.left >= n.right and abs(m.y - n.y) < max(n.height, 12)]
            if right:
                return right[0].text
    return None


def vpn_words():
    """What Settings' VPN control and About say, on one visit."""
    go_settings()
    scroll_to("InterMux VPN")
    control = row_value("InterMux VPN")
    scroll_to(re.compile(r"^Platform$"))
    scroll(part=0.3)   # the VPN line is below Platform
    return control, row_value("VPN")


def check_vpn(word, button):
    def right():
        n = dump()
        return find(word, n) and (button is None or find(button, n))
    go_settings()
    scroll_to("InterMux VPN")
    ok = wait_for(right, 20)
    run.check(ok, f'the VPN control says "{word}"' + (f' with "{button}"' if button else ""))
    control, about = vpn_words()
    run.check(control == word and about == word, f'the VPN control and About agree: "{control}" and "{about}"')


# ---- routes ------------------------------------------------------------------------------------

def routes():
    return {b["app"]: (b["iface"], b["status"]) for b in snapshot().get("bindings", [])}


def routed_to(app, iface, seconds=25):
    return wait_for(lambda: routes().get(app) == (iface, "routed"), seconds)


def adopt(pairs):
    names = dict(device.apps)
    op("batch", ops=[{"op": "adopt", "app": a, "name": names[a], "iface": i} for a, i in pairs])


def wait_networks():
    def up():
        lanes = {l["kind"]: l["name"] for l in snapshot().get("interfaces", []) if l["state"] == "up"}
        return lanes if "wifi" in lanes and "mobile" in lanes else None
    lanes = wait_for(up, 60, 1)
    if lanes:
        device.wifi, device.mobile = lanes["wifi"], lanes["mobile"]
    return lanes


def lane_title(iface):
    return next((l["title"] for l in snapshot().get("interfaces", []) if l["name"] == iface), iface)


def widget_title(iface):
    """What widgets call a network: its name, or its kind when the name is only the interface."""
    title = lane_title(iface)
    return title if title != iface else {device.wifi: "Wi-Fi", device.mobile: "Mobile"}.get(iface, title)


def app(i):
    return device.apps[i % len(device.apps)]


def set_reconnect(on):
    if not op("set_settings", reconnect_on_move=on).get("ok"):
        raise Missing("the setting does not change")


# ---- the fixture: networks the emulator does not have ------------------------------------------

def fixture(kind):
    """A snapshot with two SIMs, Ethernet and a missing network, from the engine's golden snapshot."""
    with open(GOLDEN, encoding="utf-8") as f:
        snap = json.load(f)
    rows = {b["app"]: b for b in snap["bindings"]}
    for old, i in (("browser", 0), ("video", 1), ("maps", 2)):
        rows[old]["app"], rows[old]["name"] = app(i)
    more = copy.deepcopy(rows["browser"])
    more["app"], more["name"] = app(3)
    more["iface"], more["network"] = "eth0", None
    snap["bindings"].append(more)
    snap["recently_removed"][0].update(app=app(4)[0], name=app(4)[1], removed_at=int(time.time()) - 300)
    snap["notices"] = []
    engine = snap["engine"]
    engine["vpn_active"] = True
    if kind != "networks":
        engine.update(vpn_active=False, vpn_reason="stopped", vpn_message="InterMux's VPN is off. Open InterMux to turn it back on.")
        for b in snap["bindings"]:
            b["status"] = "waiting"
    if kind == "lockdown":
        snap["bindings"] = [rows["browser"]]
    return snap


def set_fixture(kind):
    if kind is None:
        sh(f"run-as {PKG} rm -f files/ui-fixture.json")
    else:
        data = json.dumps(fixture(kind)).encode("utf-8")
        adb("push", write_temp(data), "/data/local/tmp/ui-fixture.json")
        sh(f"chmod 644 /data/local/tmp/ui-fixture.json; cat /data/local/tmp/ui-fixture.json | run-as {PKG} sh -c 'cat > files/ui-fixture.json'")
    redraw_widgets()


def write_temp(data):
    path = os.path.join(run.out, "fixture.json")
    with open(path, "wb") as f:
        f.write(data)
    return path


def redraw_widgets():
    """The debug way to redraw: an update broadcast without widget ids. It also makes the updater look again."""
    for provider in ("BoardWidget", "AppSwitchWidget", "DataSimWidget"):
        sh(f"am broadcast -a android.appwidget.action.APPWIDGET_UPDATE --include-stopped-packages -n {PKG}/{CLS}.widget.{provider}")


# ---- the home screen ---------------------------------------------------------------------------

def launcher():
    out = sh("cmd package resolve-activity --brief -a android.intent.action.MAIN -c android.intent.category.HOME")
    return out.strip().splitlines()[-1].split("/")[0] if "/" in out else ""


def boxes(nodes, inside):
    """InterMux's widgets on the home screen that contain a view with this id: [(outer node, ids)]."""
    out = []
    for n in nodes:
        if n.id == "android:id/background":
            ids = {c.id.removeprefix(PKG + ":id/") for c in n.all() if c.id.startswith(PKG)}
            if inside in ids:
                out.append((n, ids))
    return out


def home(inside=None):
    """The home screen page that has this widget: (nodes, box, ids)."""
    key("HOME")
    time.sleep(0.5)
    key("HOME")
    w, h = screen_size()
    for page in range(5):
        nodes = dump()
        found = boxes(nodes, inside) if inside else []
        if found or not inside:
            return (nodes, *(found[0] if found else (None, set())))
        swipe(int(w * 0.85), int(h * 0.55), int(w * 0.15), int(h * 0.55), 300)
        time.sleep(0.7)
    raise Missing(f"no InterMux widget with {inside} on the home screen")


def board_kind(ids):
    return next((k for k in ("segs", "lanes", "list") if k in ids), "status")


def accept_pin(name):
    """The launcher's "Add to home screen" sheet."""
    button = wait_for(lambda: next((n for n in dump() if n.pkg not in (PKG, "") and re.fullmatch(r"(?i)add( automatically| to home screen)?", n.text)), None), 25)
    if not button:
        raise Missing("the launcher does not ask to add it")
    shot(name, layout=False)
    touch(button.x, button.y)
    time.sleep(1)


def resize(inside, dx, dy):
    """Long-press the widget and drag its right or bottom handle. The box before and after."""
    _, box, _ = home(inside)
    swipe(box.x, box.top + box.height // 5, box.x, box.top + box.height // 5, 1300)
    time.sleep(1)
    shot("home-resize-handles", layout=False)
    if dy:
        swipe(box.x, box.bottom, box.x, box.bottom + dy, 1200)
    else:
        swipe(box.right, box.y, box.right + dx, box.y, 1200)
    time.sleep(1)
    key("HOME")
    nodes, after, ids = home("head")
    return box, after, ids


# ---- steps: first start and routes -------------------------------------------------------------

@step("first start")
def first_start():
    start()
    lanes = wait_networks()
    run.check(lanes, "the emulator has Wi-Fi and mobile data")
    go_routes()
    expect("routes-empty", ["Network routes", "Interfaces", "Default network", "Wi-Fi", "Mobile", "Connected",
                            "No apps routed through this interface", has("0 routed"), has("Route an app")])
    names = {a["package"]: a["name"] for a in op("apps").get("result") or []}
    device.apps = [(p, names[p]) for p in WANTED_APPS if p in names][:7]
    run.note("apps: " + ", ".join(n for _, n in device.apps))
    if len(device.apps) < 5:
        others = [(p, n) for p, n in names.items() if (p, n) not in device.apps]
        device.apps += others[:7 - len(device.apps)]


@step("choose the look")
def choose_look(look):
    go_settings()
    name = {"intermux": "InterMux", "material": "Material You"}[look]
    scroll_to("Material You")
    pick = [n for n in dump() if n.says(name) and n.clickable]
    if not pick:
        raise Missing(f"no button for {name}")
    touch(pick[-1].x, pick[-1].y)
    device.look = look
    time.sleep(1)
    pref = wait_for(lambda: look in sh(f"run-as {PKG} cat shared_prefs/ui.xml"), 10)
    run.check(pref or look == "intermux", f"the look is {name}")
    scroll_to("Material You")
    shot("look")


@step("VPN words without routes")
def vpn_without_routes():
    check_vpn("Off (no routes)", None)


@step("first route, consent and the notification question")
def first_route():
    """T1 item a. Goes through the real dialogs, as a new user does."""
    pkg, name = app(0)
    go_routes()
    tap(has("Route an app"))
    expect("add-app", ["Add app", "Choose an application and the connection it should use.", "Cancel"])
    field = find("Search installed apps") or find(has("Search by name")) or find("Search installed apps, Search by name or package…")
    if field:
        touch(field.x, field.y)
        sh(f"input text '{name.split()[0]}'")
    tap(name)
    expect("choose-network", [f"Route {name} through…", "Choose the connection it should use.", has("Mobile data")])
    tap(re.compile(r"^Mobile \S"))
    expect("consent-line", ["Allow InterMux to route apps", has("Android asks you once to allow it."), "Continue"])
    tap("Continue")
    ok = see(re.compile(r"^OK$", re.I), 25)
    shot("android-consent", layout=False)
    if ok:
        touch(ok.x, ok.y)
    else:
        run.check(False, "Android's VPN dialog")
        sh(f"appops set {PKG} ACTIVATE_VPN allow")
    run.check(routed_to(pkg, device.mobile), f"{name} is routed through mobile data")
    start()   # routing starts the app, which is in front now
    if device.sdk >= 33:
        expect("notification-question", ["Show InterMux's notification?", has("a notification with Stop"), "Continue"])
        tap("Continue")
        allow = see("Allow", 15)
        shot("android-notification-permission", layout=False)
        run.check(allow, "Android asks about notifications")
        if allow:
            touch(allow.x, allow.y)
        granted = wait_for(lambda: re.search(r"POST_NOTIFICATIONS: granted=true", sh(f"dumpsys package {PKG}")), 10)
        run.check(granted, "notifications are allowed")


def setup_routes():
    """Six or seven routes over both networks (without opening the apps)."""
    n = len(device.apps)
    adopt([(app(i)[0], device.mobile if i < n // 2 else device.wifi) for i in range(n)])
    ok = wait_for(lambda: len([1 for _, s in routes().values() if s == "routed"]) == n, 30)
    run.check(ok, f"{n} apps are routed")


@step("routes")
def routes_page():
    if len(routes()) < len(device.apps):
        setup_routes()
    go_routes()
    expect("routes", ["Network routes", app(0)[1], "Routed", "Default network", re.compile(r"More for ")])
    scroll(part=0.6)
    expect("routes-end", [app(len(device.apps) - 1)[1]])


@step("details")
def details():
    pkg, name = app(0)
    go_details(app=pkg)
    expect("details-app", ["Interface", "Traffic", pkg, "Show interface details", "Start", "Move…", "Remove route"])
    scroll()
    expect("details-app-end", ["Add to home screen", "Add switch to home screen", "Restore automatically"])
    go_details(lane=device.mobile)
    expect("details-network", ["Interface traffic", "IPv4 address", "DNS", "Speed limit", "Public IP"])
    scroll()
    shot("details-network-end")


MENU = ["Details", "Start", "Move to…", "Remove route", "Forget"]


@step("row menu near the bottom")
def menu_near_bottom():
    go_routes()
    w, h = screen_size()
    row = None
    for _ in range(8):
        rows = [n for n in dump() if n.desc.startswith("More for ") and n.height > 0]
        row = max(rows, key=lambda n: n.y, default=None)
        if row and row.y > h * 0.72:
            break
        scroll(part=0.12)
    if not row:
        raise Missing("no row menu button")
    run.check(row.y > h * 0.6, f"a row's menu button is near the bottom ({row.y} of {h})")
    touch(row.x, row.y)
    nodes = expect("menu-near-bottom", MENU)
    dp = float(re.findall(r"density: (\d+)", sh("wm density"))[-1]) / 160
    for label in MENU:
        n = find(label, nodes)
        run.check(n and n.bottom <= h and n.top >= 0 and n.height >= 30 * dp, f"{label} is on the screen in full ({n})")
    tap("Move to…")
    run.check(see("Move application", 10), "Move to… opens from that menu")
    key("BACK")


@step("row menu, landscape and the largest font")
def menu_landscape():
    """The menu fits neither above nor below: it must scroll to its last entry."""
    try:
        sh("settings put system font_scale 2.0; settings put system accelerometer_rotation 0; settings put system user_rotation 1")
        wait_for(lambda: screen_size()[0] > screen_size()[1], 15)
        time.sleep(1)
        go_routes()
        n = scroll_to(re.compile(r"^More for "))
        touch(n.x, n.y)
        nodes = expect("menu-landscape", ["Details"])
        menu = nodes[0] if nodes else None
        for _ in range(4):
            if not menu or find("Forget"):
                break
            swipe(menu.x, menu.bottom - menu.height // 5, menu.x, menu.top + menu.height // 5, 600)
        forget = find("Forget")
        shot("menu-landscape-end")
        run.check(forget, "Forget can be reached")
        key("BACK")
    finally:
        sh("settings put system font_scale 1.0; settings put system user_rotation 0")
        wait_for(lambda: screen_size()[0] < screen_size()[1] or device.tablet, 15)
        time.sleep(1)


@step("move an app, reconnect setting on and off")
def move_dialog():
    pkg, name = app(0)
    for on, note in ((False, f"{name} keeps its open connections on the old network until they close."), (True, f"{name} reconnects on the new network.")):
        set_reconnect(on)
        go_details(app=pkg)
        time.sleep(2.2)   # the next snapshot
        scroll_to("Move…")
        tap("Move…")
        expect(f"move-dialog-{'on' if on else 'off'}", ["Move application", has(note), "Cancel", re.compile(r"^Wi-Fi ")])
        if not on:
            tap("Cancel")
    tap(re.compile(r"^Wi-Fi "))
    run.check(routed_to(pkg, device.wifi), "the app moved to Wi-Fi")
    expect("moved", [re.compile(rf"^{re.escape(name)} moved to "), "Undo"], seconds=6)
    undo = find("Undo")
    if undo:
        touch(undo.x, undo.y)
        run.check(routed_to(pkg, device.mobile), "Undo moves it back")


@step("the reconnect switch in Settings")
def reconnect_switch():
    label = "Reconnect open connections when moving an app"
    value = lambda: snapshot()["settings"]["reconnect_on_move"]
    before = value()
    go_settings()
    for want in (not before, before):
        n = scroll_to(label)
        touch(n.x, n.y)
        run.check(wait_for(lambda: value() == want, 10), f"tapping it sets reconnect_on_move to {want}")
        time.sleep(1)


@step("waiting for a network")
def waiting():
    title = lane_title(device.mobile)
    sh("svc data disable")
    try:
        run.check(wait_for(lambda: routes().get(app(0)[0], ("", ""))[1] == "waiting", 40), "the route waits without mobile data")
        go_routes()
        expect("routes-waiting", [has("Waiting for "), "Missing", "Restore now"])
        go_details(app=app(0)[0])
        expect("details-waiting", ["Waiting", has(f"Waiting for {title}")])
    finally:
        sh("svc data enable")
    run.check(wait_for(lambda: routes().get(app(0)[0], ("", ""))[1] == "routed", 60), "the route is back with mobile data")


SETTINGS = [
    "VPN", "InterMux VPN", "Saved routes", "Restore routes automatically when their network comes back",
    "Route saved apps when they start, even if started outside InterMux", "Reconnect open connections when moving an app",
    "Recently removed", "Networks", "Check public IP", "Always-on VPN", "Appearance", "Recovery", "Re-apply saved routes",
    "Reset everything", "Home-screen widgets", "Ask before moving from widgets", "Show speeds on the board", "Network board",
    "Diagnostics", "Share report", "Share log", "Open reporting portal", "About", "Version", "Platform", "Engine",
]


@step("Settings, all of it")
def settings_page():
    go_settings()
    check_words("settings", read_page("settings"), SETTINGS)


@step("Open reporting portal")
def portal():
    go_settings()
    scroll_to("Open reporting portal")
    adb("logcat", "-c")
    tap("Open reporting portal")
    line = wait_for(lambda: next((l for l in adb("logcat", "-d", "-s", "ActivityTaskManager:I").splitlines() if "START u0" in l and "VIEW" in l and "reportary" in l), None), 15)
    run.check(line and "http" in line, f"it opens the portal in a browser: {(line or '')[-200:]}")
    key("HOME")


# ---- steps: the VPN control (T1 items b and c) -------------------------------------------------

def vpn_on():
    return bool((snapshot().get("engine") or {}).get("vpn_active"))


def restart_app():
    sh(f"am force-stop {PKG}")
    start()
    if not see("Network routes", 30):
        raise Missing("InterMux does not come back after a restart")
    wait_for(lambda: snapshot().get("engine", {}).get("networks_known"), 20)


def turn_on():
    go_settings()
    scroll_to("InterMux VPN")
    tap("Turn on")
    run.check(wait_for(vpn_on, 25), "Turn on brings the VPN back")


@step("VPN control in Settings")
def vpn_control():
    check_vpn("On", "Turn off")
    go_settings()
    scroll_to("InterMux VPN")
    shot("vpn-control-on")
    tap("Turn off")
    run.check(wait_for(lambda: not vpn_on(), 15), "Turn off stops the VPN")
    check_vpn("Off", "Turn on")
    go_settings()
    scroll_to("InterMux VPN")
    shot("vpn-control-off")
    go_routes()
    expect("vpn-off", ["InterMux's VPN is off", "Waiting: VPN is off", "Turn on"])
    restart_app()
    time.sleep(4)   # an unwanted start by itself would happen now
    run.check(not vpn_on(), "it stays off after InterMux starts again")
    turn_on()


@step("Stop in the notification")
def stop_notification():
    sh("cmd statusbar expand-notifications")
    title = see(has("InterMux is routing"), 15)
    shot("notification", layout=False)
    stop = find("Stop")
    if title and not stop:
        swipe(title.x, title.y, title.x, title.y + 500, 400)
        stop = see("Stop", 5)
    if not stop:
        raise Missing("no Stop in the notification")
    touch(stop.x, stop.y)
    run.check(wait_for(lambda: not vpn_on(), 15), "Stop turns the VPN off")
    sh("cmd statusbar collapse")
    go_routes()
    time.sleep(3)
    run.check(not vpn_on(), "opening InterMux does not turn it on again")
    restart_app()
    time.sleep(4)
    run.check(not vpn_on(), "it stays off after InterMux starts again")
    turn_on()


@step("disconnected in Android's settings")
def revoke():
    sh("am start -n com.android.vpndialogs/.ManageDialog")
    n = see(re.compile(r"^disconnect$", re.I), 15)
    shot("android-vpn-dialog", layout=False)
    if not n:
        raise Missing("Android's VPN dialog has no Disconnect")
    touch(n.x, n.y)
    run.check(wait_for(lambda: not vpn_on(), 15), "Disconnect turns the VPN off")
    go_routes()
    time.sleep(3)
    run.check(not vpn_on(), "opening InterMux does not turn it on again")
    nodes = dump()
    shot("vpn-disconnected")
    run.check(find(has("InterMux's VPN is off"), nodes), "it says that InterMux's VPN is off")
    run.check(not find(has("nother VPN"), nodes), "and does not blame another VPN")
    run.note("after Disconnect: " + " | ".join(words(nodes))[:400])
    restart_app()
    time.sleep(4)
    run.check(not vpn_on(), "it stays off after InterMux starts again")
    shot("vpn-disconnected-restarted")
    turn_on()


# ---- steps: widgets ----------------------------------------------------------------------------

@step("put the board on the home screen")
def pin_board():
    """T1 item d."""
    go_settings()
    scroll_to("Network board")
    tap("Add to home screen")
    accept_pin("launcher-add-board")
    nodes, box, ids = home("title")
    shot("home-board", layout=False)
    run.check(any(re.search(r"^Routing \d+ apps?$", n.text) for n in box.all()), f"the board says how many apps are routed: {words(list(box.all()))[:6]}")
    run.note(f"board {box.width} x {box.height} px, layout {board_kind(ids)}")


@step("put an App switch and a shortcut on the home screen")
def pin_switch():
    pkg, _ = app(0)
    for button, picture in (("Add switch to home screen", "launcher-add-switch"), ("Add to home screen", "launcher-add-shortcut")):
        go_details(app=pkg)
        scroll_to(button)
        tap(button)
        accept_pin(picture)
    home("buttons")
    shot("home-switch", layout=False)


@step("resize the board")
def resize_board():
    _, box, ids = home("title")
    first = board_kind(ids)
    seen = {first}
    cell = box.height // 2 if box.height > box.width // 3 else box.height
    before, after, ids = resize("title", 0, int(cell * 2.2))
    seen.add(board_kind(ids))
    shot("home-board-taller", layout=False)
    run.check(after.height > before.height, f"the board got taller: {before.height} to {after.height} px, layout {board_kind(ids)}")
    before, after, ids = resize("title", 0, -after.height + cell // 2)
    seen.add(board_kind(ids))
    shot("home-board-shorter", layout=False)
    run.check(after.height < before.height, f"the board got shorter: {before.height} to {after.height} px, layout {board_kind(ids)}")
    before, after, ids = resize("title", -before.width // 2, 0)
    seen.add(board_kind(ids))
    shot("home-board-narrower", layout=False)
    run.check(after.width < before.width, f"the board got narrower: {before.width} to {after.width} px, layout {board_kind(ids)}")
    run.check(len(seen) > 1, f"another size shows another layout: {sorted(seen)}")


def ask(on):
    """The Settings row "Ask before moving from widgets", by tapping it."""
    go_settings()
    n = scroll_to("Ask before moving from widgets")
    if n.checked != on:
        touch(n.x, n.y)
        time.sleep(1)
        n = scroll_to("Ask before moving from widgets")
    return n.checked == on


@step("move from the App switch on the home screen")
def move_from_widget():
    pkg, name = app(0)
    here = routes()[pkg][0]
    there = device.wifi if here == device.mobile else device.mobile
    title = widget_title(there)
    lane_button = has(f"{title}. Moves {name} here")
    run.check(ask(True), "the question is on")
    home("buttons")
    tap(lane_button)
    expect("widget-move-question", [f"Move {name} to {title}?", has("Moves are live."), "Don't ask again", "You can turn the question back on in Settings.", "Cancel", "Move"])
    tap("Move", pkg=PKG)
    run.check(routed_to(pkg, there), f"the widget's sheet moves the app to {title}")

    back = widget_title(here)
    home("buttons")
    tap(has(f"{back}. Moves {name} here"))
    tap("Don't ask again")
    tap("Move", pkg=PKG)
    run.check(routed_to(pkg, here), f"and back to {back}")
    home("buttons")
    tap(lane_button)
    run.check(routed_to(pkg, there), "after Don't ask again one tap moves it")
    run.check(find("Don't ask again") is None, "without the question")
    shot("home-switch-moved", layout=False)
    run.check(ask(True), "Settings turns the question back on")


def stage(kind):
    pkg, name = app(0)
    key("HOME")
    sh(f"am start -W -f 0x10008000 -n {PKG}/{CLS}.debug.WidgetStageActivity --es show {kind} --es app {pkg} --es label '{name}'")
    if not see(re.compile(r"^(BoardWidget|AppSwitchWidget) \d+ x \d+$"), 20):
        raise Missing("the widget sizes do not show (are widgets bound?)")
    wait_for(lambda: not find("InterMux"), 10)   # the loading layout


@step("every widget size")
def widget_sizes(name="widgets"):
    for kind in ("boards", "small"):
        stage(kind)
        have = read_page(f"{name}-{kind}")
        run.check(not any("not bound" in w for w in have), f"{kind}: every size is there")
        if kind == "small":
            check_words(name, have, [has("Moves "), has("Opens Move to")])


@step("Move to… from the small App switch")
def small_switch():
    pkg, name = app(0)
    here = routes()[pkg][0]
    there = device.wifi if here == device.mobile else device.mobile
    stage("small")
    tap(has("Opens Move to"))
    expect("widget-move-sheet", [f"Move {name} to…", has("Moves are live."), "Default network", "Now", "Cancel"])
    tap(re.compile(rf"^{re.escape(widget_title(there))}, "))
    run.check(routed_to(pkg, there), f"the sheet moves the app to {widget_title(there)}")


@step("Last known")
def last_known():
    """T1 item e: the board after InterMux's process is gone."""
    home("title")
    sh(f"am force-stop {PKG}")
    redraw_widgets()
    ok = wait_for(lambda: any(has("Last known").search(t) for t in words(dump())), 20)
    shot("home-last-known", layout=False)
    run.check(ok, "the board says Last known")
    start()
    if not vpn_on():
        wait_for(vpn_on, 20)
    run.check(vpn_on(), "the VPN and its routes come back when InterMux opens")
    home("title")
    run.check(wait_for(lambda: not any(has("Last known").search(t) for t in words(dump())), 20), "and the board is up to date again")


@step("two SIMs, Ethernet and a missing network")
def sims():
    """T1 item f. The snapshot is a file; the screens and the widgets are the real ones."""
    set_fixture("networks")
    go_routes()
    expect("sims-routes", [has("SIM 1 · Jio"), "Ethernet", "Missing"])
    scroll(part=0.6)
    expect("sims-routes-end", [has("SIM 2 · Airtel"), "Not in use", has("is not the default data SIM")])
    go_details(lane="sim4")
    expect("sims-details", ["Mobile", has("SIM 2 · Airtel"), "Not in use"])
    go_details(app=app(0)[0])
    scroll_to("Move…")
    tap("Move…")
    expect("sims-move", ["Move application", "Not in use", re.compile(r"^Ethernet ")])
    key("BACK")
    enabled = wait_for(lambda: "DataSimWidget" in sh("dumpsys appwidget"), 20)
    run.check(enabled, "the Data SIM widget is offered with two SIMs")
    time.sleep(1)
    widget_words = []
    for kind in ("boards", "small"):
        stage(kind)
        widget_words += read_page(f"sims-widgets-{kind}")
    check_words("sims-widgets", widget_words, ["Data SIM", has("SIM 2"), has("Not in use"), has("1 app waiting"), "Switch"])


@step("the Data SIM widget on the home screen")
def pin_sim():
    sh(f"am start -W -f 0x10008000 -n {PKG}/{CLS}.debug.WidgetStageActivity --es pin sim")
    accept_pin("launcher-add-sim")
    home("chips")
    shot("home-data-sim", layout=False)


@step("VPN off, on every widget and with lockdown")
def lockdown():
    set_fixture("off")
    go_routes()
    expect("fixture-vpn-off", ["InterMux's VPN is off", "Waiting: VPN is off", has("use the default network until it is back on")])
    stage("boards")
    check_words("widgets-off", read_page("off-widgets-boards"), ["VPN is off", "Turn on"])
    stage("small")
    read_page("off-widgets-small")
    # Lockdown is remembered from the running VPN service, which this emulator does not set to Always-on.
    sh(f"am force-stop {PKG}")
    sh(f"run-as {PKG} sed -i 's#</map>#<boolean name=\"always_on\" value=\"true\" /><boolean name=\"lockdown\" value=\"true\" /></map>#' shared_prefs/ui.xml")
    set_fixture("lockdown")
    go_routes()
    expect("lockdown-routes", ["InterMux's VPN is off", has("apps have no connection until it is back on")])
    tap(re.compile(r"^More for "))
    tap("Remove route")
    expect("lockdown-warning", ["Remove the last route?", has("Android then blocks the internet for every app"), "Remove route", "Cancel"])
    tap("Cancel")
    go_settings()
    scroll_to("InterMux as Always-on VPN")
    expect("lockdown-settings", ["Blocks without VPN", has("cuts the whole phone off")])


@step("back to the real networks")
def clear_fixture():
    sh(f"am force-stop {PKG}")
    sh(f"run-as {PKG} sed -i -e 's#<boolean name=\"always_on\"[^>]*>##' -e 's#<boolean name=\"lockdown\"[^>]*>##' shared_prefs/ui.xml")
    set_fixture(None)
    start()
    run.check(wait_for(lambda: len(routes()) == len(device.apps), 30), "the real routes are back")
    if not wait_for(vpn_on, 20):
        turn_on()


# ---- steps: other modes ------------------------------------------------------------------------

@step("pictures")
def pictures(widgets=True):
    """The main screens in the mode that is set now: dark, or a large font."""
    pkg, name = app(0)
    go_routes()
    expect("routes", ["Network routes", app(0)[1], "Routed"])
    n = scroll_to(re.compile(r"^More for "))
    touch(n.x, n.y)
    expect("menu", ["Details"])
    key("BACK")
    go_details(app=pkg)
    expect("details-app", [pkg])
    scroll()
    shot("details-app-end")
    scroll_to("Move…") if find("Move…") else to_top()
    scroll_to("Move…")
    tap("Move…")
    expect("move-dialog", ["Move application", "Cancel"])
    key("BACK")
    go_details(lane=device.mobile)
    expect("details-network", ["Interface traffic"])
    go_settings()
    check_words("settings", read_page("settings"), ["InterMux VPN", "Open reporting portal", "Version"])
    if widgets:
        for kind in ("boards", "small"):
            stage(kind)
            read_page(f"widgets-{kind}")
        tap(has("Opens Move to"))
        expect("widget-move-sheet", [f"Move {name} to…", "Default network"])
        key("BACK")


@step("home screen")
def home_pictures():
    for inside, picture in (("title", "home-board"), ("buttons", "home-switch")):
        home(inside)
        shot(picture, layout=False)


# ---- the whole run -----------------------------------------------------------------------------

@step("prepare")
def prepare(apk):
    adb("wait-for-device")
    adb("root")
    time.sleep(1)
    adb("wait-for-device")
    if sh("id -u").strip() != "0":
        raise SystemExit("this test needs an emulator image with adb root")
    device.sdk = int(sh("getprop ro.build.version.sdk").strip() or 0)
    adb("logcat", "-c")
    adb("logcat", "-G", "8M")
    sh("svc power stayon true; settings put system screen_off_timeout 1800000; wm dismiss-keyguard")
    sh("settings put secure immersive_mode_confirmations confirmed; settings put system font_scale 1.0; cmd uimode night no")
    sh("svc wifi enable; svc data enable")
    out = adb("install", "-r", apk, timeout=180)
    if "Success" not in out:
        raise SystemExit(f"the APK does not install: {out}")
    sh(f"appwidget grantbind --package {PKG} --user 0")
    w, h = screen_size()
    density = sh("wm density").split()[-1]
    run.note(f"Android API {device.sdk}, {w} x {h}, density {density}, launcher {launcher()}")


def night(on):
    sh(f"cmd uimode night {'yes' if on else 'no'}")
    wait_for(lambda: ("yes" if on else "no") in sh("cmd uimode night"), 10)
    time.sleep(1)


def ready(look):
    """The networks, the look, the permission and saved routes, without the dialogs a new user sees."""
    run.mode = f"{look} light"
    first_start()
    if look == "material":
        choose_look(look)
    sh(f"appops set {PKG} ACTIVATE_VPN allow")
    setup_routes_step()


def app_part(look):
    """As a new user: the first route, then every page and the VPN control."""
    run.mode = f"{look} light"
    first_start()
    if look == "material":
        choose_look(look)
    vpn_without_routes()
    first_route()
    routes_page()
    details()
    menu_near_bottom()
    move_dialog()
    reconnect_switch()
    waiting()
    settings_page()
    vpn_control()
    stop_notification()
    revoke()
    portal()


def widgets_part(look):
    ready(look)
    pin_board()
    pin_switch()
    move_from_widget()
    widget_sizes()
    small_switch()
    if not device.tablet:
        last_known()
    night(True)
    run.mode = f"{look} dark"
    home_pictures()
    night(False)
    run.mode = f"{look} light"
    resize_board()   # last: the picture before it is of the board as it is added


def modes_part(look):
    """Dark, large font and landscape; then networks and states the emulator does not have."""
    ready(look)
    if device.tablet:
        pictures(widgets=False)
    night(True)
    run.mode = f"{look} dark"
    pictures()
    sims()
    set_fixture(None)
    night(False)
    if not device.tablet:
        run.mode = f"{look} large font"
        sh("settings put system font_scale 1.5")
        pictures()
        sh("settings put system font_scale 1.0")
        menu_landscape()
    run.mode = f"{look} light"
    sims()
    pin_sim()
    lockdown()
    clear_fixture()


PARTS = {"app": app_part, "widgets": widgets_part, "modes": modes_part}


@step("six routes")
def setup_routes_step():
    if device.sdk >= 33:   # else InterMux asks for it over the page
        sh(f"pm grant {PKG} android.permission.POST_NOTIFICATIONS")
    start()
    setup_routes()
    go_routes()


def main():
    global run, device
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--apk", required=True)
    p.add_argument("--look", choices=("intermux", "material"), default="intermux")
    p.add_argument("--device", choices=("phone", "tablet"), default="phone")
    p.add_argument("--part", choices=tuple(PARTS), required=True, help="the parts do not depend on each other: run them at the same time")
    p.add_argument("--out", default="screens-out")
    p.add_argument("--minutes", type=float, default=15)
    p.add_argument("--strict", action="store_true", help="fail when any check is not met")
    a = p.parse_args()
    device = Device()
    device.tablet = a.device == "tablet"
    run = Run(a.out, f"Screens: {a.device}, {a.look}, {a.part}", a.minutes)
    try:
        prepare(a.apk)
        PARTS[a.part](a.look)
    finally:
        run.step_name = "end"
        run.crash_check()
        with open(os.path.join(a.out, "logcat.txt"), "w", encoding="utf-8") as f:
            f.write(adb("logcat", "-d"))
        text = run.write()
        summary = os.environ.get("GITHUB_STEP_SUMMARY")
        if summary:
            with open(summary, "a", encoding="utf-8") as f:
                f.write(text + "\n")
    missed = [r for r in run.rows if not r[1]]
    print(f"\n{len(run.rows) - len(missed)} of {len(run.rows)} checks met, {run.shots} pictures")
    for s, _, t in missed:
        print(f"  not met: {s}: {t}")
    if run.crashes:
        sys.exit("InterMux crashed")
    if missed and a.strict:
        sys.exit("some checks are not met")


if __name__ == "__main__":
    main()
