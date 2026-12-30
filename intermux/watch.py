"""Root watcher: tears down bindings whose applications have exited, so routing is reset automatically.

Runs as a systemd service (packaging/linux/intermux-watch.service) or as `intermux watch` under root.
Each pass is the same as "Teardown idle": a binding with no processes left in its namespace is removed,
and its routing, NAT rules and namespace go with it once no other application uses that interface.

Each pass also keeps saved routes in step with their networks (engine.restore_pass: put a route back when its
network returns, keep it blocked while it is away, or take it off the route when the user does not want it
restored) and, for users who turned it on, moves newly started processes of a saved app onto its route.

A pass first runs a cheap, lock-free check (one stat per process, no state write). The full teardown,
which takes the state lock, scans /proc several times and rewrites the state file, only runs when
that check finds something idle. Without the check the watcher would fsync the state file every pass.
"""

from __future__ import annotations

import logging
import os
import signal
import threading
import time
from typing import Any, Callable, Dict, Iterable, List, Optional, Set

from intermux import config, engine, restore, state
from intermux.system import adopt as adopt_sys
from intermux.system import netinfo, procs

log = logging.getLogger("intermux.watch")

DEFAULT_INTERVAL = 2.0       # also the polling interval of route_on_start


def live_netns_inodes(proc_dir: str = "/proc") -> Set[int]:
    """Inodes of every network namespace that has at least one process (one stat per process)."""
    found: Set[int] = set()
    try:
        entries = os.listdir(proc_dir)
    except OSError:
        return found
    for entry in entries:
        if not entry.isdigit():
            continue
        try:
            found.add(os.stat(f"{proc_dir}/{entry}/ns/net").st_ino)
        except OSError:
            continue
    return found


def needs_teardown(st: state.State, live: Set[int], ns_inode: Callable[[str], Optional[int]],
                   group_pids: Callable[[str], Iterable[int]]) -> bool:
    """True when a pass of teardown_idle would change something. Pure apart from the injected lookups.

    Something is idle when a binding's namespace has no processes (or is gone), when an interface has a
    subnet but no binding (plumbing left by a failed launch), or when an adoption's cgroup is empty.
    """
    bound_ifaces = {b.iface for b in st.bindings}
    for binding in st.bindings:
        ino = ns_inode(binding.namespace)
        if ino is None or ino not in live:
            return True
    if any(iface not in bound_ifaces for iface in st.subnets):
        return True
    # None means the group could not be read: treat it as still in use rather than release a live app.
    return any(_empty_group(group_pids(a.group)) for a in st.adoptions)


def _empty_group(pids: Optional[Iterable[int]]) -> bool:
    return pids is not None and not list(pids)


def _has_arp_prev(st: state.State) -> bool:
    prev = getattr(st, "arp_prev", None)
    return isinstance(prev, dict) and bool(prev)


def _default_check() -> bool:
    st = state.load_state(config.STATE_FILE)
    if not (st.bindings or st.subnets or st.adoptions):
        return _has_arp_prev(st)
    return needs_teardown(st, live_netns_inodes(), procs.netns_inode, adopt_sys.read_group_pids_or_none)


def _has_routes() -> bool:
    st = state.load_state(config.STATE_FILE)
    return bool(st.subnets or st.adoptions or _has_arp_prev(st))


def refresh_adoption_routes() -> Dict[str, Any]:
    """Re-add the route table (interface default, kill-switch fallback, IPv6 blackhole) of every adoption
    whose interface is back. Runs under the state lock; touches no state."""
    adoptions = state.load_state(config.STATE_FILE).adoptions
    if not adoptions:
        return {}
    try:
        current = {i.name: i for i in netinfo.list_interfaces()}
    except Exception as exc:  # noqa: BLE001
        log.warning("cannot list interfaces: %s", exc)
        return {}
    slots = adopt_sys.refresh_adoptions(adoptions, current)
    return {"refreshed_adoptions": slots} if slots else {}


def _has_live_routes() -> bool:
    st = state.load_state(config.STATE_FILE)
    return any(not b.released for b in st.bindings) or bool(st.adoptions)


_gone: Dict[Any, float] = {}


def _restore_pass() -> Dict[str, Any]:
    return engine.restore_pass(gone=_gone)


def start_users(st: state.State) -> Set[int]:
    """Users who turned route_on_start on and have a saved route with restore on. Pure."""
    return {r.uid for r in st.saved_routes if r.restore and st.setting(r.uid, "route_on_start")}


class StartScanner:
    """Finds processes that appeared since the last pass, cheaply: one directory listing, and a stat, a link read
    and a read of `comm` only for each new process of a user in `uids`. The first pass only records what
    runs, so apps that were already open are not touched."""

    def __init__(self, proc_dir: str = "/proc") -> None:
        self.proc_dir = proc_dir
        self.seen: Optional[Set[int]] = None

    def scan(self, uids: Set[int]) -> List[restore.NewProc]:
        try:
            pids = {int(entry) for entry in os.listdir(self.proc_dir) if entry.isdigit()}
        except OSError:
            return []
        first, previous = self.seen is None, self.seen or set()
        self.seen = pids
        if first or not uids:
            return []
        found: List[restore.NewProc] = []
        for pid in sorted(pids - previous):
            try:
                uid = os.stat(f"{self.proc_dir}/{pid}").st_uid
            except OSError:
                continue
            if uid not in uids:
                continue
            try:
                exe = os.path.realpath(os.readlink(f"{self.proc_dir}/{pid}/exe"))
            except OSError:
                exe = ""
            try:
                with open(f"{self.proc_dir}/{pid}/comm", "rb") as fh:
                    comm = fh.read().decode("utf-8", errors="replace").rstrip("\n")
            except OSError:
                comm = ""
            found.append(restore.NewProc(pid, uid, exe, comm))
        return found


_scanner = StartScanner()


def _new_processes() -> List[restore.NewProc]:
    """New processes that could match a saved route; the state is read only when someone wants route_on_start."""
    st = state.load_state(config.STATE_FILE)
    return _scanner.scan(start_users(st))


FULL_REFRESH_EVERY = 60.0     # seconds between re-checks of NAT, forwarding and firewalld (costlier)
_last_full = [float("-inf")]


def _refresh_routes() -> Dict[str, Any]:
    """Routes every pass; NAT, forwarding and the firewalld entry once a minute (a firewall reload drops them)."""
    now = time.monotonic()
    full = now - _last_full[0] >= FULL_REFRESH_EVERY
    if full:
        _last_full[0] = now
    return engine.refresh_routes(full=full)


def run_once(teardown: Optional[Callable[[], Dict[str, Any]]] = None,
             refresh: Optional[Callable[[], Dict[str, Any]]] = None, *,
             check: Optional[Callable[[], bool]] = None,
             routes: Optional[Callable[[], bool]] = None,
             refresh_adoptions: Optional[Callable[[], Dict[str, Any]]] = None,
             restore_routes: Optional[Callable[[], Dict[str, Any]]] = None,
             live: Optional[Callable[[], bool]] = None,
             new_processes: Optional[Callable[[], List[restore.NewProc]]] = None,
             route_new: Optional[Callable[[List[restore.NewProc]], Dict[str, Any]]] = None) -> Dict[str, Any]:
    """One pass: tear down idle bindings, then re-add policy routes the kernel dropped.

    `check` (default: the cheap idle check) decides whether teardown runs; `routes` (default: state has
    subnets) decides whether the route refresh runs. Neither step writes state unless something changed.
    Returns the merged reports, or {} when nothing needed doing. Errors propagate to run().
    """
    idle = (check or _default_check)()
    want_refresh = (routes or _has_routes)()
    want_restore = (live or _has_live_routes)()
    started = (new_processes or _new_processes)()
    if not idle and not want_refresh and not want_restore and not started:
        return {}
    teardown = teardown or engine.teardown_idle
    refresh = refresh or _refresh_routes
    refresh_adoptions = refresh_adoptions or refresh_adoption_routes
    restore_routes = restore_routes or _restore_pass
    route_new = route_new or engine.route_new_processes
    report: Dict[str, Any] = {}
    with state.state_lock():
        if idle:
            report.update(teardown())
        if want_restore:
            report.update(restore_routes())
        if want_refresh:
            report.update(refresh())
            report.update(refresh_adoptions())
        if started:
            report.update(route_new(started))
    removed = report.get("removed") or []
    if removed:
        log.info("released idle bindings: %s", ", ".join(str(r) for r in removed))
    for key, label in (("restored", "put back"), ("paused", "paused"), ("removed", "taken off their route"),
                       ("routed_on_start", "routed on start")):
        if report.get(key):
            log.info("%s: %s", label, ", ".join(str(r) for r in report[key]))
    torn = report.get("torn_down_ifaces") or []
    if torn:
        log.info("removed routing for: %s", ", ".join(str(t) for t in torn))
    return report


def run(interval: float = DEFAULT_INTERVAL, *, iterations: Optional[int] = None,
        sleep: Optional[Callable[[float], Any]] = None) -> int:
    """Loop until SIGTERM/SIGINT (or `iterations` passes, for tests). Returns 0 on a clean stop."""
    stop = threading.Event()

    def request_stop(_signum: int, _frame: Any) -> None:
        stop.set()

    signal.signal(signal.SIGTERM, request_stop)
    signal.signal(signal.SIGINT, request_stop)
    # Waiting on the event (not time.sleep) lets a stop request end the wait at once.
    wait = sleep or stop.wait
    passes = 0
    while not stop.is_set():
        try:
            run_once()
        except Exception:  # keep watching: one bad pass must not stop the service
            log.exception("teardown pass failed; retrying")
        passes += 1
        if iterations is not None and passes >= iterations:
            break
        wait(interval)
    return 0


def main() -> int:
    os.umask(0o022)
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(levelname)s %(name)s: %(message)s")
    return run()

