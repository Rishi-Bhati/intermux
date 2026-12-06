"""Decisions of the root watcher about saved routes. Pure: every lookup is passed in, nothing touches the system.

Two questions:
1. A route's network went away (or came back, or came back under another adapter name). What now?
   `plan_lane` answers; `GONE_GRACE` and `settled` keep a link flap from making noise.
2. A process started that matches a saved route's app. Should it be moved onto the route?
   `start_targets` answers.
"""

from __future__ import annotations

import os
from dataclasses import dataclass
from typing import Any, Dict, Iterable, List, Mapping, Optional, Sequence, Tuple

# A network that is not seen for this long counts as gone. The watcher looks every 2 s, so a network has to be
# missing in two passes in a row. A Wi-Fi roam between two access points of one network is shorter than this.
GONE_GRACE = 1.5

ACTIVE, RETARGET, PAUSED, REMOVE = "active", "retarget", "paused", "remove"


@dataclass(frozen=True)
class Link:
    """What the watcher knows about one interface right now."""
    name: str
    bindable: bool            # up, with an address and a way out
    ssid: Optional[str] = None


@dataclass(frozen=True)
class Plan:
    kind: str                 # ACTIVE | RETARGET | PAUSED | REMOVE
    dev: Optional[str] = None  # the interface the route should leave through (ACTIVE, RETARGET)
    leak_risk: bool = False   # the interface is up but on another network: block at once, do not wait


def same_network(network: Optional[str], ssid: Optional[str]) -> bool:
    """True when an interface on `ssid` counts as the route's `network`. A route without a network name matches
    any; an interface whose network name cannot be read is given the benefit of the doubt."""
    return network is None or ssid is None or network == ssid


def links_from(interfaces: Iterable[Any], ssids: Mapping[str, str]) -> Dict[str, Link]:
    """Links from netinfo.Interface objects and an {interface: ssid} map."""
    return {i.name: Link(i.name, bool(getattr(i, "bindable", False)), ssids.get(i.name)) for i in interfaces}


def plan_lane(*, iface: str, network: Optional[str], links: Mapping[str, Link],
              restore: bool, auto_restore: bool, egress: Optional[str] = None) -> Plan:
    """Where should a route that was made on `iface` (on `network`) leave now?

    - the interface is there, usable, and on the same network: ACTIVE on it;
    - it is gone but another usable interface is connected to the same network: RETARGET to it (only when
      restoring is wanted);
    - nothing fits and restoring is wanted: PAUSED (blocked, never sent through another network);
    - nothing fits and restoring is not wanted: REMOVE (the app goes back to the default network).

    `egress` is the interface the route leaves through now when that is not `iface` (a retargeted route). If
    that interface is up but has moved to another network, blocking cannot wait for the grace time.
    """
    want = restore and auto_restore
    home = links.get(iface)
    if home is not None and home.bindable and same_network(network, home.ssid):
        return Plan(ACTIVE, iface)
    away = links.get(egress) if egress else None
    risk = bool(home is not None and home.bindable) or bool(
        away is not None and away.bindable and not same_network(network, away.ssid))  # up, but another network
    if want and network is not None:
        for name in sorted(links):
            other = links[name]
            if name != iface and other.bindable and other.ssid == network:
                return Plan(RETARGET, name)
    if want:
        return Plan(PAUSED, None, leak_risk=risk)
    return Plan(REMOVE, None, leak_risk=risk)


def settled(plan: Plan, first_seen: Optional[float], now: float, grace: float = GONE_GRACE) -> bool:
    """True when a plan may be carried out. ACTIVE always; a PAUSED or REMOVE plan after the grace time, or at
    once when traffic could otherwise leak into another network; RETARGET after the grace time too (a
    renamed adapter takes a moment to get its address)."""
    if plan.kind == ACTIVE or plan.leak_risk:
        return True
    return first_seen is not None and now - first_seen >= grace


def track(first_seen: Dict[Any, float], key: Any, plan: Plan, now: float) -> Optional[float]:
    """Remember when a lane first looked gone. Forgets it once the lane is fine again. Returns the time."""
    if plan.kind == ACTIVE:
        first_seen.pop(key, None)
        return None
    return first_seen.setdefault(key, now)


# ---------------------------------------------------------------------------
# route_on_start
# ---------------------------------------------------------------------------

@dataclass(frozen=True)
class NewProc:
    pid: int
    uid: int
    exe: str                  # resolved executable path, "" when unreadable
    comm: str


def proc_matches_app(proc: NewProc, app: str, comm_names: Sequence[str], real_app: Optional[str] = None) -> bool:
    """The same test as procs.find_app_procs: the process name is one of the app's names, or its executable
    is the app (compared after resolving links)."""
    names = set(comm_names) if comm_names else {os.path.basename(app)[:15]}
    if proc.comm in names:
        return True
    return bool(proc.exe) and proc.exe == (real_app or app)


def start_targets(new_procs: Sequence[NewProc], saved: Sequence[Any], settings: Mapping[int, bool],
                  links: Mapping[str, Link], comm_names: Any, real_path: Any = lambda p: p
                  ) -> List[Tuple[int, str, str]]:
    """Which new processes should be routed, as (uid, iface, app) with each pair listed once.

    `saved` are state.SavedRoute-like objects; `settings` maps uid -> route_on_start; `comm_names(app)` and
    `real_path(app)` are injected. Only routes with restore on, whose owner turned route_on_start on, and
    whose interface is usable and on the right network. Never matches another user's process. An app saved on
    two lanes goes to the first one."""
    found: List[Tuple[int, str, str]] = []
    for route in saved:
        if not route.restore or not settings.get(route.uid):
            continue
        link = links.get(route.iface)
        if link is None or not link.bindable or not same_network(route.network, link.ssid):
            continue
        names = comm_names(route.app)
        real = real_path(route.app)
        for proc in new_procs:
            if proc.uid != route.uid or not proc_matches_app(proc, route.app, names, real):
                continue
            if not any(uid == route.uid and app == route.app for uid, _iface, app in found):
                found.append((route.uid, route.iface, route.app))
    return found
