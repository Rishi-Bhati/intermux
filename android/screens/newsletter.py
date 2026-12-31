#!/usr/bin/env python3
"""Clicks through InterMux's newsletter offer on an emulator and saves a picture of each step.

    android/screens/newsletter.py --apk app-debug.apk

The card comes at the third opening with a working route, never before. "Maybe later" brings it back
once, three days on, and then never again. After "Don't ask again" or a sign-up it does not come back.
A sign-up from Settings is confirmed and ended, one from the card is only made. Days pass by moving the
dates that the app has saved into the past, not by changing the phone's clock.

A small server in this file stands in for the mailing list, on 127.0.0.1 of the phone, so nothing
reaches the real one. Needs a debug APK and an emulator you can throw away: the app's data is erased.
Pictures and report.md land in ./newsletter-out. Anything unexpected fails the run.
"""
import argparse
import datetime
import json
import os
import re
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import updates as ui
from updates import PKG, adb, expect, find, note, put, see, sh, shot, tap

PORT = 8795
PROJECT = "/p/intermux"
EMAIL = "sam@example.com"
CARD = "Hear about new versions"
LATER = "You can subscribe any time in Settings."
SETTINGS = "Manage routes, the newsletter, updates, and diagnostics."


class MailingList:
    """What the app asked for, and where its sign-up stands."""

    def __init__(self):
        self.asked, self.state, self.sign_up = [], "not_asked", None

    def answer(self, path, body):
        self.asked.append(path)
        if path == "/v1/config":
            return {"ok": True, "project": {"id": "intermux", "name": "InterMux", "public_signup": True},
                    "prompt_policy": {"first_ask_after_days": 0, "reask_after_days": 30, "max_asks": 2}}
        if path == "/v1/subscribe":
            self.state, self.sign_up = "pending", body
            return {"ok": True, "next": "check_email", "signup_token": "token-of-this-test"}
        if path == "/v1/status":
            return {"ok": True, "state": self.state, "channel": "stable"}
        if path == "/v1/unsubscribe" and body.get("signup_token") == "token-of-this-test":
            self.state = "unsubscribed"
            return {"ok": True}
        return None


server = MailingList()


class Handler(BaseHTTPRequestHandler):
    def reply(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        path = self.path.split("?")[0].removeprefix(PROJECT)
        answer = server.answer(path, json.loads(body or b"{}"))
        data = json.dumps(answer or {"ok": False, "error": "not_found"}).encode("utf-8")
        self.send_response(200 if answer else 404)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_POST = reply

    def log_message(self, *args):
        pass


def check(ok, what):
    return note(ok, f"{ui.mode}: {what}")


def new_phone(name, snapshot):
    """InterMux as just installed, with one app routed and working."""
    global server
    ui.mode, server = name, MailingList()
    sh(f"am force-stop {PKG}; pm clear {PKG}; pm grant {PKG} android.permission.POST_NOTIFICATIONS")
    put("files/ui-fixture.json", snapshot)
    put("files/newsletter-url", f"http://127.0.0.1:{PORT}{PROJECT}")
    # An update notice would go before the card.
    put("shared_prefs/updates.xml", """<?xml version='1.0' encoding='utf-8' standalone='yes' ?>
<map>
    <boolean name="check_on_open" value="false" />
</map>""")


def open_app():
    sh(f"am force-stop {PKG}")
    sh(f"am start -W -n {PKG}/.ui.MainActivity")
    if not see("Network routes", 90):   # an emulator that has just started is slow
        check(False, "the routes page opens, instead of: " + " | ".join(n.text for n in ui.dump() if n.text)[:300])
        shot("not-open")


def open_settings():
    """Back would leave InterMux if Settings were not open yet."""
    for _ in range(3):
        tap("Settings", 30)
        if see(SETTINGS, 20):
            return
    check(False, "Settings opens")


def leave_and_return():
    """To Settings and back: the routes page appears again."""
    open_settings()
    sh("input keyevent KEYCODE_BACK")
    see("Network routes")
    time.sleep(1)


def no_card(when):
    open_app()
    time.sleep(2)
    at_once = find(CARD)
    leave_and_return()
    check(at_once is None and find("Network routes") is not None and find(CARD) is None, f"no card {when}")


def third_opening():
    no_card("at the first opening")
    no_card("at the second opening")
    check(server.asked == [], "nothing was sent to the mailing list so far")
    open_app()
    end = time.monotonic() + 20
    while "/v1/config" not in server.asked and time.monotonic() < end:
        time.sleep(0.5)
    time.sleep(1)
    leave_and_return()
    check(see(CARD, 5) is not None, "the card comes at the third opening")
    expect("Subscribe…", "Maybe later", "Don't ask again")
    check(server.asked == ["/v1/config"], f"only the list's settings were asked for ({server.asked})")


def answer(words, picture):
    tap(words)
    expect(LATER)
    check(find(CARD) is None, f'the card goes after "{words}"')
    shot(picture)


def days_pass(days):
    """Everything the app has saved with a date happened that much earlier."""
    sh(f"am force-stop {PKG}")

    def earlier(match):
        then = datetime.datetime.fromisoformat(match[1]) - datetime.timedelta(days=days)
        return then.isoformat() + match[2]

    for name in ("bydel", "newsletter"):
        path = f"shared_prefs/{name}.xml"
        old = sh(f"run-as {PKG} cat {path}")
        new, dates = re.subn(r"(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)((?:\.\d+)?Z)", earlier, old)
        if name == "bydel" and not dates:
            check(False, "the app has saved a date")
        if dates:
            put(path, new)


def subscribe():
    """Fills in the form that is open."""
    see("Email", 10)
    time.sleep(1)
    sh(f"input text {EMAIL}")
    time.sleep(1)
    shot("form")
    tap("Subscribe")
    expect(f"Almost done. Confirm with the link we sent to {EMAIL}.")
    sent = {k: v for k, v in (server.sign_up or {}).items() if k != "install_id"}
    version = sh(f"dumpsys package {PKG} | grep -m1 versionName").split("=")[-1].strip().split("+")[0]
    channel = "beta" if "-" in version else "stable"
    check(sent == {"email": EMAIL, "platform": "android", "version": version, "build_channel": channel},
          f"the sign-up says no more than address, system and version, and is a {channel} one ({sent})")


def later_twice():
    third_opening()
    shot("1-card")
    answer("Maybe later", "2-later")
    no_card("at the next opening")
    days_pass(2)
    no_card("after 2 days")
    days_pass(1.05)
    open_app()
    check(see(CARD, 10) is not None, "the card comes back after 3 days")
    shot("3-card-again")
    answer("Maybe later", "4-later-again")
    no_card("at the opening after the reminder")
    days_pass(4)
    no_card("4 days after the reminder")
    days_pass(60)
    no_card("two months after the reminder")


def never():
    third_opening()
    answer("Don't ask again", "1-never")
    days_pass(4)
    no_card("after 4 days")
    days_pass(60)
    no_card("after two months")


def settings():
    open_app()
    open_settings()
    ui.scroll_to("Subscribe…")
    expect("News by email", "Off")
    shot("1-settings")
    tap("Subscribe…")
    subscribe()
    ui.scroll_to("Cancel sign-up")
    expect("Confirm by email")
    server.state = "subscribed"   # the link in the email was opened
    check(see("You're subscribed to InterMux news.", 60) is not None, "the confirmation shows by itself")
    check(find("~Almost done.") is None, "nothing still asks to confirm")
    ui.scroll_to("Unsubscribe")
    expect("On")
    shot("2-subscribed")
    tap("Unsubscribe")
    expect("Unsubscribe?")
    over = [n for n in ui.dump() if n.text == "Unsubscribe" and n.clickable][-1:]   # the page below has one too
    if check(bool(over), "the question can be answered"):
        sh(f"input tap {over[0].x} {over[0].y}")
    expect("You're unsubscribed.")
    check(server.state == "unsubscribed", "the mailing list knows")
    shot("3-unsubscribed")
    no_card("at the second opening")
    no_card("at the third opening")
    days_pass(4)
    no_card("after 4 days")
    days_pass(60)
    no_card("after two months")


def from_card():
    third_opening()
    tap("Subscribe…")
    subscribe()
    check(find(CARD) is None, "the card goes after the sign-up")
    shot("after")
    no_card("at the next opening")
    days_pass(4)
    no_card("after 4 days")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--apk", required=True)
    args = p.parse_args()
    ui.OUT = "newsletter-out"
    os.makedirs(ui.OUT, exist_ok=True)
    listener = ThreadingHTTPServer(("127.0.0.1", PORT), Handler)
    threading.Thread(target=listener.serve_forever, daemon=True).start()
    adb("wait-for-device")
    sh("svc power stayon true; wm dismiss-keyguard; settings put secure immersive_mode_confirmations confirmed")
    # A real keyboard keeps the drawn one, which covers the form's button, away.
    sh("settings put secure show_ime_with_hard_keyboard 0")
    out = adb("install", "-r", args.apk, timeout=180).decode("utf-8", "replace")
    if "Success" not in out:
        sys.exit(f"the APK does not install: {out}")
    adb("reverse", f"tcp:{PORT}", f"tcp:{PORT}")
    with open(ui.GOLDEN, encoding="utf-8") as f:
        snap = json.load(f)
    snap["notices"] = []
    snap["engine"]["vpn_active"] = True
    snap["bindings"] = [b for b in snap["bindings"] if b["status"] == "routed"]
    adb("logcat", "-c")
    for name, steps in (("later", later_twice), ("never", never), ("settings", settings), ("from-card", from_card)):
        new_phone(name, json.dumps(snap))
        steps()
    crashes = sh(f"logcat -d -b crash | grep -A12 'Process: {PKG}'")
    bad = sum(not ok for ok, _ in ui.report)
    text = f"# Newsletter offer: {len(ui.report) - bad} of {len(ui.report)} as expected\n\n"
    text += "".join(f"- {'ok' if ok else '**MISSING**'}: {what}\n" for ok, what in ui.report)
    if crashes:
        text += f"\n## InterMux crashed\n\n```\n{crashes}\n```\n"
    with open(f"{ui.OUT}/report.md", "w", encoding="utf-8") as f:
        f.write(text)
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write(text)
    if crashes:
        sys.exit("InterMux crashed:\n" + crashes)
    if bad:
        sys.exit(f"{bad} checks were not met")


if __name__ == "__main__":
    main()
