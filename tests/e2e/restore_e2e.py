#!/usr/bin/env python3
"""Driver of restore-e2e.sh: runs inside the privileged container as root.

Everything here is real: routes are made through the unprivileged bridge (as the user `tester`), the root
helper and the root watcher; the network is a set of veth pairs towards a "world" namespace that runs an HTTP
server which answers with the address it saw the client at. The address tells which way a request took:

    10.77.0.2  uplink up0 (the lane the apps are routed through)
    10.78.0.2  uplink up1 (the same Wi-Fi network under another adapter name)
    10.88.0.2  the default network (def0)
"""
import json
import os
import subprocess
import sys
import threading
import time

UP0, UP1, DEFAULT = "10.77.0.2", "10.78.0.2", "10.88.0.2"
APP_ONE, APP_TWO = "/usr/local/bin/probe-app", "/usr/local/bin/probe-two"
UID = 4242
FAKE = "/run/intermux/ssids.json"
SLICE = f"/sys/fs/cgroup/user.slice/user-{UID}.slice/session-1.scope"
FAILED = []


def ok(msg):
    print(f"OK   {msg}", flush=True)


def fail(msg):
    FAILED.append(msg)
    print(f"FAIL {msg}", flush=True)


def check(cond, msg):
    (ok if cond else fail)(msg)
    return cond


def sh(cmd, **kw):
    return subprocess.run(cmd, shell=True, capture_output=True, text=True, **kw)


# --- the probe apps' logs --------------------------------------------------------------------------------

def log_lines(app):
    try:
        with open(f"/tmp/{os.path.basename(app)}.log") as fh:
            rows = [line.split() for line in fh.read().splitlines()]
    except OSError:
        return []
    return [(float(r[0]), int(r[1]), r[2]) for r in rows if len(r) == 3]


def wait_for(app, ip, within, since=None, label=None):
    """Seconds until the app's log shows `ip` (after `since`), or None."""
    since = since if since is not None else time.time()
    end = since + within
    while time.time() < end + 0.5:
        for t, _pid, seen in log_lines(app):
            if t >= since and seen == ip:
                return t - since
        time.sleep(0.2)
    return None


def seen_since(app, since):
    return {ip for t, _pid, ip in log_lines(app) if t >= since}


def pids(app):
    return sorted({pid for _t, pid, _ip in log_lines(app)})


# --- the bridge --------------------------------------------------------------------------------------------

class Bridge:
    def __init__(self):
        env = {"PATH": "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin", "HOME": "/home/tester",
               "XDG_CONFIG_HOME": "/home/tester/.config", "PYTHONPATH": "/src", "PYTHONDONTWRITEBYTECODE": "1"}
        self.proc = subprocess.Popen(
            ["setpriv", f"--reuid={UID}", f"--regid={UID}", "--clear-groups", "python3", "-m", "intermux", "gui-bridge"],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env, cwd="/tmp", text=True)
        self.next_id = 1
        self.replies = {}
        self.cond = threading.Condition()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.proc.stdout:
            try:
                msg = json.loads(line)
            except ValueError:
                continue
            if "id" in msg:
                with self.cond:
                    self.replies[msg["id"]] = msg
                    self.cond.notify_all()

    def call(self, op, args=None, timeout=90):
        request_id = self.next_id
        self.next_id += 1
        self.proc.stdin.write(json.dumps({"v": 1, "id": request_id, "op": op, "args": args or {}}) + "\n")
        self.proc.stdin.flush()
        end = time.time() + timeout
        with self.cond:
            while request_id not in self.replies:
                if not self.cond.wait(max(0.0, end - time.time())):
                    raise TimeoutError(f"no reply to {op}")
            return self.replies.pop(request_id)

    def result(self, op, args=None, **kw):
        reply = self.call(op, args, **kw)
        if "error" in reply:
            raise RuntimeError(f"{op}: {reply['error']}")
        return reply["result"]

    def snapshot(self):
        return self.result("snapshot", {"force": True})

    def close(self):
        try:
            self.proc.stdin.close()
            self.proc.wait(timeout=10)
        except Exception:
            self.proc.kill()


def helper(action, params):
    """A request straight to the root helper, as the pkexec wrapper would send it for `tester`."""
    env = dict(os.environ, PKEXEC_UID=str(UID), PYTHONPATH="/src")
    done = subprocess.run(["python3", "-m", "intermux", "helper"], input=json.dumps(
        {"v": 1, "action": action, "params": params}), capture_output=True, text=True, env=env)
    return json.loads(done.stdout)


def start_host_app(app, as_uid=UID):
    """Start the app outside InterMux, as the user, inside the user's own cgroup (so Remove route can put it back)."""
    cmd = (f"echo $$ > {SLICE}/cgroup.procs; exec setpriv --reuid={as_uid} --regid={as_uid} --clear-groups {app}"
           if as_uid else f"exec {app}")
    return subprocess.Popen(["sh", "-c", cmd], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                            stderr=subprocess.DEVNULL, start_new_session=True)


def kill_apps():
    sh("pkill -f 'probe-app|probe-two'; sleep 0.5; pkill -9 -f 'probe-app|probe-two'")


def reset_world():
    """Back to a clean slate between scenarios: no apps, no routes (root's and the user's), uplinks up, no fake
    network names. Settings are set by each scenario."""
    kill_apps()
    helper("reset", {"kill_apps": True})
    sh("rm -f /home/tester/.config/intermux/routes.json")      # the user's saved routes start empty too
    sh("ip link set up0 up; ip route replace default via 10.77.0.1 dev up0 metric 600")
    sh("ip link set up1 up; ip route replace default via 10.78.0.1 dev up1 metric 700")
    try:
        os.unlink(FAKE)
    except OSError:
        pass
    for app in (APP_ONE, APP_TWO):
        sh(f": > /tmp/{os.path.basename(app)}.log; chmod 666 /tmp/{os.path.basename(app)}.log")
    time.sleep(1)


def titles(snap):
    return {row["name"]: row for row in snap["interfaces"]}


def binding(snap, app, iface="up0"):
    return next((row for row in snap["bindings"] if row["app"] == app and row["iface"] == iface), None)


def notice_texts(snap):
    return [n["text"] for n in snap["notices"]]


def wait_snapshot(bridge, pred, within, label):
    end = time.time() + within
    last = None
    while time.time() < end:
        last = bridge.snapshot()
        if pred(last):
            return last
        time.sleep(0.5)
    fail(f"timeout waiting for: {label}")
    return last


# ================================================================================================================

def scenario_namespace(bridge):
    print("\n== namespace route (app started through InterMux)")
    reset_world()
    bridge.result("set_settings", {"auto_restore": True, "route_on_start": False})
    t0 = time.time()
    results = bridge.result("batch", {"ops": [{"op": "bind", "iface": "up0", "app": APP_ONE}]})
    check(results[0].get("ok") is True, f"bind through the bridge and helper: {results[0].get('error') or 'ok'}")
    check(wait_for(APP_ONE, UP0, 15, t0) is not None, "traffic leaves through the uplink (10.77.0.2)")
    pid = pids(APP_ONE)[-1]
    snap = bridge.snapshot()
    row = binding(snap, APP_ONE)
    check(bool(row) and row["status"] == "routed" and row["saved"] and row["restore"], f"row is routed and saved: {row and row['status']}")
    lane = titles(snap)["up0"]
    check(lane["title"] == "up0" and lane["state"] == "up" and lane["can_set_dns"] and lane["can_check_ip"],
          f"lane fields: title={lane['title']} state={lane['state']}")

    # Remove route: new connections use the default network within 2 s, no restart.
    t = time.time()
    reply = bridge.result("remove_route", {"iface": "up0", "app": APP_ONE})
    check(reply["undo"]["op"] == "restore_route", "remove_route replies with an undo")
    took = wait_for(APP_ONE, DEFAULT, 2.0, t)
    check(took is not None, f"after remove_route new connections use the default network within 2 s ({took and round(took, 2)} s)")
    check(pids(APP_ONE)[-1] == pid and pids(APP_ONE) == [pid], "the app was not restarted (same pid)")
    snap = bridge.snapshot()
    check(binding(snap, APP_ONE) is None, "the removed route is no longer a row")
    check([r["app"] for r in snap["recently_removed"]] == [APP_ONE], "it is listed under Recently removed")

    # Undo.
    t = time.time()
    bridge.result("restore_route", {"iface": "up0", "app": APP_ONE})
    took = wait_for(APP_ONE, UP0, 3.0, t)
    check(took is not None, f"Undo (restore_route) sends it through the uplink again ({took and round(took, 2)} s)")
    check(pids(APP_ONE) == [pid], "still the same process after Undo")
    snap = bridge.snapshot()
    row = binding(snap, APP_ONE)
    check(bool(row) and row["status"] == "routed" and not snap["recently_removed"], "row is back, Recently removed is empty")

    # The uplink goes away: nothing leaks, the route waits, and it comes back by itself within 5 s.
    print("-- uplink down, auto_restore on")
    t_down = time.time()
    sh("ip link set up0 down")
    snap = wait_snapshot(bridge, lambda s: (binding(s, APP_ONE) or {}).get("status") == "waiting"
                         and any("paused" in x for x in notice_texts(s)), 9, "row waiting + paused notice")
    row = binding(snap, APP_ONE)
    check(bool(row) and row["status"] == "waiting", f"row reads waiting while the uplink is down: {row and row['status']}")
    lane = titles(snap)["up0"]
    check(lane["state"] == "down" and lane["waiting"], f"lane is down and waiting: state={lane['state']} waiting={lane['waiting']}")
    check(any(t.startswith("up0 is gone. probe-app paused") for t in notice_texts(snap)), f"notice says paused: {notice_texts(snap)}")
    time.sleep(1.5)
    leaked = seen_since(APP_ONE, t_down + 0.3) - {"ERR"}
    check(not leaked, f"no traffic leaked while the uplink was down (saw {sorted(seen_since(APP_ONE, t_down + 0.3))})")
    t_up = time.time()
    sh("ip link set up0 up; ip route replace default via 10.77.0.1 dev up0 metric 600")
    took = wait_for(APP_ONE, UP0, 5.0, t_up)
    check(took is not None, f"traffic resumes through the uplink within 5 s of its return ({took and round(took, 2)} s)")
    check(pids(APP_ONE) == [pid], "same process, no restart")
    snap = wait_snapshot(bridge, lambda s: any("is back" in x for x in notice_texts(s)), 6, "back notice")
    check(any(t == "up0 is back. probe-app is routed through it again." for t in notice_texts(snap)), f"notice says it is back: {notice_texts(snap)}")
    ids = [n["id"] for n in snap["notices"]]
    check(ids == sorted(set(ids)) and len(ids) <= 10, f"notice ids only go up: {ids}")


def scenario_live_move(bridge):
    print("\n== live move of a namespace route (app started through InterMux)")
    reset_world()
    bridge.result("set_settings", {"auto_restore": True, "route_on_start": False})
    t0 = time.time()
    results = bridge.result("batch", {"ops": [{"op": "bind", "iface": "up0", "app": APP_ONE}]})
    check(results[0].get("ok") is True, f"bind: {results[0].get('error') or 'ok'}")
    check(wait_for(APP_ONE, UP0, 15, t0) is not None, "traffic through up0")
    pid = pids(APP_ONE)[-1]
    row = binding(bridge.snapshot(), APP_ONE)
    check(bool(row) and row.get("live_move") is True, f"live_move is true for an app alone in its namespace: {row and row.get('live_move')}")

    t = time.time()
    bridge.result("move_app", {"iface": "up0", "app": APP_ONE, "to": "up1", "running_policy": "adopt"})
    took = wait_for(APP_ONE, UP1, 3.0, t)
    check(took is not None, f"moved live to up1: new connections use the second uplink ({took and round(took, 2)} s)")
    check(pids(APP_ONE) == [pid], "same pid, the app was not restarted")
    snap = bridge.snapshot()
    row = binding(snap, APP_ONE, "up1")
    check(bool(row) and row["status"] == "routed" and row["saved"], f"the snapshot lists it on up1 as routed: {row and row['status']}")
    check(binding(snap, APP_ONE, "up0") is None, "and no longer on up0")
    check(row and row.get("live_move") is True, "it can be moved again")

    t = time.time()
    bridge.result("move_app", {"iface": "up1", "app": APP_ONE, "to": "up0", "running_policy": "adopt"})
    took = wait_for(APP_ONE, UP0, 3.0, t)
    check(took is not None and pids(APP_ONE) == [pid], f"moved back: through the first uplink again, same pid ({took and round(took, 2)} s)")
    check(binding(bridge.snapshot(), APP_ONE, "up0") is not None, "the route is on up0 again")

    # Remove route and Undo on the moved lane.
    t = time.time()
    bridge.result("move_app", {"iface": "up0", "app": APP_ONE, "to": "up1", "running_policy": "adopt"})
    check(wait_for(APP_ONE, UP1, 3.0, t) is not None, "moved to up1 again")
    t = time.time()
    reply = bridge.result("remove_route", {"iface": "up1", "app": APP_ONE})
    check(wait_for(APP_ONE, DEFAULT, 2.5, t) is not None, "remove_route on the moved lane: default network within 2.5 s")
    check(binding(bridge.snapshot(), APP_ONE, "up1") is None, "the removed route is not a row")
    t = time.time()
    bridge.result(reply["undo"]["op"], reply["undo"]["args"])
    check(wait_for(APP_ONE, UP1, 4.0, t) is not None, "Undo puts it back on up1 (the moved lane), not on up0")
    check(pids(APP_ONE) == [pid], "same pid after Undo")

    # The target lane goes away with auto-restore on: the app pauses, then resumes.
    print("-- target uplink down, auto_restore on")
    t_down = time.time()
    sh("ip link set up1 down")
    snap = wait_snapshot(bridge, lambda s: (binding(s, APP_ONE, "up1") or {}).get("status") == "waiting", 9, "moved row waiting")
    row = binding(snap, APP_ONE, "up1")
    check(bool(row) and row["status"] == "waiting", f"the moved route pauses while up1 is down: {row and row['status']}")
    time.sleep(1.5)
    leaked = seen_since(APP_ONE, t_down + 0.3) - {"ERR"}
    check(not leaked, f"no traffic leaked while it was paused (saw {sorted(seen_since(APP_ONE, t_down + 0.3))})")
    t_up = time.time()
    sh("ip link set up1 up; ip route replace default via 10.78.0.1 dev up1 metric 700")
    took = wait_for(APP_ONE, UP1, 6.0, t_up)
    check(took is not None, f"it resumes through up1 when up1 returns ({took and round(took, 2)} s)")
    check(pids(APP_ONE) == [pid], "same pid, no restart")
    snap = wait_snapshot(bridge, lambda s: (binding(s, APP_ONE, "up1") or {}).get("status") == "routed", 6, "moved row routed")

    # With restore off the app falls back to the default network.
    print("-- target uplink down, route's restore off")
    bridge.result("set_route_options", {"iface": "up1", "app": APP_ONE, "restore": False})
    t_down = time.time()
    sh("ip link set up1 down")
    took = wait_for(APP_ONE, DEFAULT, 9.0, t_down)
    check(took is not None, f"with restore off it falls back to the default network ({took and round(took, 2)} s)")
    sh("ip link set up1 up; ip route replace default via 10.78.0.1 dev up1 metric 700")
    snap = wait_snapshot(bridge, lambda s: binding(s, APP_ONE, "up1") is None and s["recently_removed"], 6, "removed row")
    check(any(r["app"] == APP_ONE and r["iface"] == "up1" for r in snap["recently_removed"]), "it sits under Recently removed on up1")
    undo = [n["undo"] for n in snap["notices"] if n["undo"]]
    t = time.time()
    if undo:
        bridge.result(undo[-1]["op"], undo[-1]["args"])
    check(wait_for(APP_ONE, UP1, 5.0, t) is not None, "Undo from the notice puts it back on up1")
    bridge.result("set_route_options", {"iface": "up1", "app": APP_ONE, "restore": True})

    # stop_app, then start_app starts a fresh route on the lane it was moved to.
    bridge.result("stop_app", {"iface": "up1", "app": APP_ONE})
    time.sleep(1.5)
    row = binding(bridge.snapshot(), APP_ONE, "up1")
    check(bool(row) and not row["running"], f"stop_app on the moved lane stops it: {row and row['status']}")
    sh(f": > /tmp/{os.path.basename(APP_ONE)}.log; chmod 666 /tmp/{os.path.basename(APP_ONE)}.log")
    reply = bridge.result("start_app", {"iface": "up1", "app": APP_ONE})
    check(isinstance(reply.get("pid"), int), f"start_app starts it again: {reply}")
    check(wait_for(APP_ONE, UP1, 10.0) is not None, "the new process leaves through up1")
    row = binding(bridge.snapshot(), APP_ONE, "up1")
    check(bool(row) and row["status"] == "routed", f"one routed row on up1: {row and row['status']}")

    # An app that shares the namespace cannot move live.
    print("-- two apps in one namespace")
    reset_world()
    t0 = time.time()
    results = bridge.result("batch", {"ops": [{"op": "bind", "iface": "up0", "app": APP_ONE},
                                             {"op": "bind", "iface": "up0", "app": APP_TWO}]})
    check(all(r.get("ok") for r in results), f"two apps on up0: {[r.get('error') for r in results]}")
    check(wait_for(APP_ONE, UP0, 15, t0) is not None and wait_for(APP_TWO, UP0, 15, t0) is not None, "both through up0")
    snap = bridge.snapshot()
    rows = [binding(snap, APP_ONE), binding(snap, APP_TWO)]
    check(all(r and r.get("live_move") is False for r in rows), f"live_move is false while another app shares the namespace: {[r and r.get('live_move') for r in rows]}")
    try:
        bridge.result("move_app", {"iface": "up0", "app": APP_ONE, "to": "up1", "running_policy": "adopt"})
        fail("move_app adopt should refuse while the namespace is shared")
    except RuntimeError as exc:
        check("needs_restart" in str(exc), f"move_app adopt: needs_restart ({str(exc)[:120]})")
    check(seen_since(APP_ONE, time.time() - 2) == {UP0}, "the refused move changed nothing")
    sh("pkill -f probe-two; sleep 0.3; pkill -9 -f probe-two")
    time.sleep(1.5)
    row = wait_snapshot(bridge, lambda s: (binding(s, APP_ONE) or {}).get("live_move") is True, 8, "live_move true again")
    check((binding(row, APP_ONE) or {}).get("live_move") is True, "live_move is true again once the other app has exited")


def scenario_auto_restore_off(bridge):
    print("\n== auto_restore off (namespace route)")
    reset_world()
    bridge.result("set_settings", {"auto_restore": False})
    t0 = time.time()
    results = bridge.result("batch", {"ops": [{"op": "bind", "iface": "up0", "app": APP_ONE}]})
    check(results[0].get("ok") is True, "bind")
    check(wait_for(APP_ONE, UP0, 15, t0) is not None, "traffic through the uplink")
    pid = pids(APP_ONE)[-1]
    t_down = time.time()
    sh("ip link set up0 down")
    took = wait_for(APP_ONE, DEFAULT, 8.0, t_down)
    check(took is not None, f"with auto_restore off the app falls back to the default network ({took and round(took, 2)} s)")
    check(pids(APP_ONE) == [pid], "same process, no restart")
    snap = wait_snapshot(bridge, lambda s: any("now uses the default network" in x for x in notice_texts(s)), 6, "removed notice")
    check(any(t == "up0 is gone. probe-app now uses the default network." for t in notice_texts(snap)), f"notice: {notice_texts(snap)}")
    check(binding(snap, APP_ONE) is None and [r["app"] for r in snap["recently_removed"]] == [APP_ONE],
          "route left the table and sits in Recently removed")
    undo = [n["undo"] for n in snap["notices"] if n["undo"]]
    check(bool(undo) and undo[-1]["op"] == "restore_route", "the notice offers Undo")
    sh("ip link set up0 up; ip route replace default via 10.77.0.1 dev up0 metric 600")
    t_up = time.time()
    time.sleep(6)
    check(seen_since(APP_ONE, t_up + 1.0) == {DEFAULT}, f"nothing is restored automatically (saw {sorted(seen_since(APP_ONE, t_up + 1.0))})")
    # Undo restores the route without a restart (the app is still inside its namespace).
    bridge.result(undo[-1]["op"], undo[-1]["args"])
    check(wait_for(APP_ONE, UP0, 4.0) is not None, "Undo puts the route back")
    check(pids(APP_ONE) == [pid], "after Undo it is still the same process")
    bridge.result("forget_route", {"iface": "up0", "app": APP_ONE})
    snap = bridge.snapshot()
    check(binding(snap, APP_ONE) is None and not snap["recently_removed"], "forget_route deletes the route entirely")
    check(wait_for(APP_ONE, DEFAULT, 3.0) is not None, "forgetting a live route also takes the app off it")
    bridge.result("set_settings", {"auto_restore": True})


def scenario_adopted(bridge):
    print("\n== adopted route (app started outside InterMux)")
    reset_world()
    app = start_host_app(APP_TWO)
    time.sleep(1.5)
    check(wait_for(APP_TWO, DEFAULT, 4, time.time() - 2) is not None, "the app starts on the default network")
    pid = pids(APP_TWO)[-1]
    t = time.time()
    results = bridge.result("batch", {"ops": [{"op": "bind", "iface": "up0", "app": APP_TWO, "running_policy": "adopt"}]})
    check(results[0].get("ok") is True, f"bind with running_policy adopt moves it without restarting: {results[0].get('error') or 'ok'}")
    took = wait_for(APP_TWO, UP0, 4.0, t)
    check(took is not None and pids(APP_TWO) == [pid], f"new connections use the uplink, same pid ({took and round(took, 2)} s)")
    row = binding(bridge.snapshot(), APP_TWO)
    check(bool(row) and row["kind"] == "shifted" and row["status"] == "routed", f"row: {row and (row['kind'], row['status'])}")

    # Move to the other uplink without restarting.
    t = time.time()
    bridge.result("move_app", {"iface": "up0", "app": APP_TWO, "to": "up1", "running_policy": "adopt"})
    took = wait_for(APP_TWO, UP1, 3.0, t)
    check(took is not None and pids(APP_TWO) == [pid], f"move_app with adopt: now through up1, same pid ({took and round(took, 2)} s)")
    snap = bridge.snapshot()
    check(binding(snap, APP_TWO, "up1") is not None and binding(snap, APP_TWO, "up0") is None, "the route moved lanes")
    t = time.time()
    bridge.result("move_app", {"iface": "up1", "app": APP_TWO, "to": "up0", "running_policy": "adopt"})
    check(wait_for(APP_TWO, UP0, 3.0, t) is not None, "and back to up0")

    # Remove + undo.
    t = time.time()
    bridge.result("remove_route", {"iface": "up0", "app": APP_TWO})
    took = wait_for(APP_TWO, DEFAULT, 2.0, t)
    check(took is not None and pids(APP_TWO) == [pid], f"remove_route: default network within 2 s, same pid ({took and round(took, 2)} s)")
    t = time.time()
    bridge.result("restore_route", {"iface": "up0", "app": APP_TWO})
    check(wait_for(APP_TWO, UP0, 4.0, t) is not None, "restore_route moves it back without restarting")

    # Uplink down with auto_restore on: blocked, then back.
    t_down = time.time()
    sh("ip link set up0 down")
    time.sleep(4)
    leaked = seen_since(APP_TWO, t_down + 0.3) - {"ERR"}
    check(not leaked, f"adopted app: nothing leaks while the uplink is down (saw {sorted(seen_since(APP_TWO, t_down + 0.3))})")
    row = binding(bridge.snapshot(), APP_TWO)
    check(bool(row) and row["status"] == "waiting", f"adopted row is waiting: {row and row['status']}")
    t_up = time.time()
    sh("ip link set up0 up; ip route replace default via 10.77.0.1 dev up0 metric 600")
    took = wait_for(APP_TWO, UP0, 5.0, t_up)
    check(took is not None, f"adopted app resumes within 5 s ({took and round(took, 2)} s)")
    check(pids(APP_TWO) == [pid], "same process")
    app.terminate()


def scenario_same_network_new_adapter():
    print("\n== the same Wi-Fi name on another adapter (helper level, names from the test hook)")
    reset_world()
    with open(FAKE, "w") as fh:
        json.dump({"up0": "mist"}, fh)
    app = start_host_app(APP_TWO)
    time.sleep(1.5)
    t = time.time()
    reply = helper("adopt", {"iface": "up0", "app": APP_TWO, "network": "mist", "restore": True, "auto_restore": True})
    check(reply.get("ok") is True, f"adopt with network=mist: {reply.get('error') or 'ok'}")
    check(wait_for(APP_TWO, UP0, 4.0, t) is not None, "traffic through up0")
    pid = pids(APP_TWO)[-1]
    # up0 disappears, the same network shows up on up1.
    t = time.time()
    sh("ip link set up0 down")
    with open(FAKE, "w") as fh:
        json.dump({"up1": "mist"}, fh)
    took = wait_for(APP_TWO, UP1, 5.0, t)
    check(took is not None, f"the route moves to up1, the same network under a new name, within 5 s ({took and round(took, 2)} s)")
    check(pids(APP_TWO) == [pid], "same process")
    # up1 now joins another network: blocked at once, never leaked.
    t = time.time()
    with open(FAKE, "w") as fh:
        json.dump({"up1": "other"}, fh)
    time.sleep(4.5)
    leaked = seen_since(APP_TWO, t + 2.0) - {"ERR"}
    check(not leaked, f"on another network the route stays blocked (saw {sorted(seen_since(APP_TWO, t + 2.0))})")
    t = time.time()
    with open(FAKE, "w") as fh:
        json.dump({"up1": "mist"}, fh)
    check(wait_for(APP_TWO, UP1, 5.0, t) is not None, "when the network name is back the route resumes")
    app.terminate()


def scenario_namespace_other_adapter():
    print("\n== namespace route follows its network to another adapter")
    reset_world()
    with open(FAKE, "w") as fh:
        json.dump({"up0": "mist"}, fh)
    t = time.time()
    reply = helper("bind", {"iface": "up0", "app": APP_ONE, "network": "mist", "restore": True, "auto_restore": True})
    check(reply.get("ok") is True, f"bind with network=mist: {reply.get('error') or 'ok'}")
    check(wait_for(APP_ONE, UP0, 15, t) is not None, "traffic through up0")
    pid = pids(APP_ONE)[-1]
    t = time.time()
    sh("ip link set up0 down")
    with open(FAKE, "w") as fh:
        json.dump({"up1": "mist"}, fh)
    took = wait_for(APP_ONE, UP1, 6.0, t)
    check(took is not None, f"the namespace now leaves through up1 ({took and round(took, 2)} s)")
    check(pids(APP_ONE) == [pid], "same process")


def scenario_route_on_start(bridge):
    print("\n== route_on_start")
    reset_world()
    t0 = time.time()
    results = bridge.result("batch", {"ops": [{"op": "bind", "iface": "up0", "app": APP_ONE}]})
    check(results[0].get("ok") is True, "bind (saves the route)")
    check(wait_for(APP_ONE, UP0, 15, t0) is not None, "through the uplink")
    kill_apps()
    time.sleep(5)       # the watcher drops the finished binding; the saved route stays
    snap = bridge.snapshot()
    row = binding(snap, APP_ONE)
    check(bool(row) and row["status"] == "not_running" and row["saved"], f"a saved route whose app is gone reads not_running: {row and row['status']}")
    check(titles(snap)["up0"]["state"] == "up", "its lane stays")
    reply = bridge.result("set_settings", {"route_on_start": True})
    check(reply["settings"]["route_on_start"] is True and reply["synced"], f"set_settings route_on_start on, synced to root: {reply}")
    time.sleep(2.5)     # one watcher pass records the running processes
    sh(f": > /tmp/{os.path.basename(APP_ONE)}.log; chmod 666 /tmp/{os.path.basename(APP_ONE)}.log")
    other = start_host_app(APP_TWO)       # no saved route: must stay on the default network
    t = time.time()
    app = start_host_app(APP_ONE)         # started outside InterMux, like from the Start menu
    took = wait_for(APP_ONE, UP0, 8.0, t)
    check(took is not None, f"a new process of the saved app is routed on its own ({took and round(took, 2)} s)")
    time.sleep(2)
    check(seen_since(APP_TWO, t) == {DEFAULT}, f"an app without a route is left alone (saw {sorted(seen_since(APP_TWO, t))})")
    # Another user's process of the same app is never touched.
    root_app = start_host_app(APP_ONE, as_uid=0)
    time.sleep(5)
    mine = {ip for _t, pid, ip in log_lines(APP_ONE) if pid == root_app.pid}
    check(mine and mine <= {DEFAULT}, f"another user's copy of the app is never touched (saw {sorted(mine)})")
    app.terminate()
    root_app.terminate()
    other.terminate()
    bridge.result("set_settings", {"route_on_start": False})


def scenario_start_app(bridge):
    print("\n== start_app and the remembered running choice")
    reset_world()
    results = bridge.result("batch", {"ops": [{"op": "bind", "iface": "up0", "app": APP_ONE}]})
    check(results[0].get("ok") is True, "bind")
    kill_apps()
    time.sleep(5)
    sh(f": > /tmp/{os.path.basename(APP_ONE)}.log; chmod 666 /tmp/{os.path.basename(APP_ONE)}.log")
    reply = bridge.result("start_app", {"iface": "up0", "app": APP_ONE})
    check(isinstance(reply.get("pid"), int), f"start_app starts the saved route's app: {reply}")
    check(wait_for(APP_ONE, UP0, 10.0) is not None, "started through the uplink")
    try:
        bridge.result("start_app", {"iface": "up0", "app": "/usr/local/bin/never-saved"})
        fail("start_app on an unsaved route should fail")
    except RuntimeError as exc:
        check("not_saved" in str(exc), f"start_app on an unsaved route: {exc}")
    bridge.result("set_route_options", {"iface": "up0", "app": APP_ONE, "running_choice": "adopt", "restore": False})
    row = binding(bridge.snapshot(), APP_ONE)
    check(bool(row) and row["running_choice"] == "adopt" and row["restore"] is False, f"route options saved: {row and (row['running_choice'], row['restore'])}")
    kill_apps()


def main():
    bridge = Bridge()
    try:
        scenario_namespace(bridge)
        scenario_live_move(bridge)
        scenario_auto_restore_off(bridge)
        scenario_adopted(bridge)
        scenario_same_network_new_adapter()
        scenario_namespace_other_adapter()
        scenario_route_on_start(bridge)
        scenario_start_app(bridge)
    finally:
        bridge.close()
        reset_world()
    print()
    if FAILED:
        print(f"SOME FAILED ({len(FAILED)}):")
        for msg in FAILED:
            print("  -", msg)
        return 1
    print("ALL OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
