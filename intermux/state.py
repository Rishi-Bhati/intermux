from __future__ import annotations

import fcntl
import ipaddress
import json
import logging
import os
import re
import tempfile
import time
from contextlib import contextmanager
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any, Dict, Iterator, List, Optional

from intermux import config
from intermux.config import LOCK_FILE, STATE_FILE, SUBNET_BASE_OCTET

log = logging.getLogger("intermux.state")

_REQUIRED_BINDING_KEYS = ("iface", "app", "namespace", "subnet", "table", "priority")
_POOL = ipaddress.IPv4Network(f"10.{SUBNET_BASE_OCTET}.0.0/16")
_MAX_TABLE = 0x7FFFFFFF
_MAX_PRIORITY = 32765


def valid_pool_subnet(value: Any) -> bool:
    """True when value is a canonical /24 inside the InterMux pool with third octet 1..254."""
    if not isinstance(value, str):
        return False
    try:
        net = ipaddress.IPv4Network(value, strict=True)
    except ValueError:
        return False
    return net.prefixlen == 24 and net.subnet_of(_POOL) and 1 <= net.network_address.packed[2] <= 254


@dataclass
class Binding:
    iface: str
    app: str                 # absolute path of the application binary
    app_name: str            # basename of app
    namespace: str           # e.g. ns_1a2b3c4d
    subnet: str              # e.g. 10.200.7.0/24
    table: int
    priority: int
    profile_mode: str = "default"    # "default" | "separate"
    log_path: str = ""
    created_at: str = ""             # ISO 8601 UTC
    pid: Optional[int] = None        # pid of the launched process (session leader); None in old state
    uid: Optional[int] = None        # requesting user; old bindings fall back to their live pid
    restore: bool = True             # put the route back when its network returns (per-route flag)
    network: Optional[str] = None    # network name (SSID) the route belongs to, when the link is Wi-Fi
    released: bool = False           # taken off its route but still running: leaves through the default network
    moved_to: Optional[str] = None   # lane it was moved to without a restart: the namespace leaves through it

    @property
    def lane(self) -> str:
        """The lane the route is shown and handled on: where it was moved to, else the interface of its namespace."""
        return self.moved_to or self.iface


@dataclass
class Adoption:
    id: str                  # 8..32 lowercase hex
    iface: str
    app: str                 # absolute path
    app_name: str
    slot: int
    group: str               # adopt.group_rel(id)
    mark: int
    table: int
    priority: int
    uid: int                 # owner of the adoption
    pids: List[int] = field(default_factory=list)   # snapshot at adoption time
    created_at: str = ""     # ISO 8601 UTC
    origins: Dict[str, str] = field(default_factory=dict)   # pid -> original cgroup v2 path
    restore: bool = True     # put the route back when its network returns (per-route flag)
    network: Optional[str] = None   # network name (SSID) the route belongs to, when the link is Wi-Fi
    paused: bool = False     # its network is away: traffic is blocked until it returns
    egress: Optional[str] = None    # interface it leaves through when that is not `iface` (same network, new name)


@dataclass
class SavedRoute:
    """A route a user saved, as far as root needs it: to start-route an app and to know its restore flag."""
    uid: int
    iface: str
    app: str
    restore: bool = True
    network: Optional[str] = None


@dataclass
class Event:
    """Something the watcher did that the user's window turns into a notice. Kept in a short ring."""
    id: int
    uid: int
    kind: str                # "paused" | "restored" | "removed"
    iface: str
    app: str
    name: str
    network: Optional[str] = None
    at: str = ""


MAX_EVENTS = 50
MAX_SAVED_ROUTES = 400
EVENT_KINDS = ("paused", "restored", "removed")
DEFAULT_EGRESS = "*default"      # egress value of a lane whose apps were taken off their route
USER_SETTING_KEYS = ("auto_restore", "route_on_start", "reconnect_on_move")
DEFAULT_ON_SETTINGS = ("auto_restore", "reconnect_on_move")   # the others default to off
RESET_HOST_KEY = "host"          # flow_resets key of the host table; a namespace uses "ns:<name>"


@dataclass
class State:
    version: int = 1
    subnets: Dict[str, str] = field(default_factory=dict)   # iface -> cidr
    bindings: List[Binding] = field(default_factory=list)
    ip_forward_prev: Optional[str] = None                   # value before we first enabled forwarding
    adoptions: List[Adoption] = field(default_factory=list)
    dns: Dict[str, List[str]] = field(default_factory=dict)   # iface -> DNS servers chosen by hand
    limits: Dict[str, Dict[str, Optional[float]]] = field(default_factory=dict)  # iface -> {"down", "up"} Mbit/s
    # iface -> where that interface's namespace really leaves: another interface (the same network under a new
    # name), DEFAULT_EGRESS (its apps were taken off the route), or "" (its network is away: blocked). Absent
    # means the namespace leaves through the interface itself.
    egress: Dict[str, str] = field(default_factory=dict)
    user_settings: Dict[str, Dict[str, bool]] = field(default_factory=dict)   # uid -> {auto_restore, route_on_start}
    saved_routes: List[SavedRoute] = field(default_factory=list)
    events: List[Event] = field(default_factory=list)
    last_event_id: int = 0
    # Reject windows for open connections that were reset on a move: key (RESET_HOST_KEY or "ns:<namespace>")
    # -> epoch seconds when the window has ended and its table can be deleted.
    flow_resets: Dict[str, float] = field(default_factory=dict)
    # Per-card ARP sysctl values before InterMux raised them on shared-subnet cards: iface -> {knob: prev}.
    arp_prev: Dict[str, Dict[str, str]] = field(default_factory=dict)

    def forget_iface(self, iface: str) -> None:
        """Drop everything kept per interface once its namespace is gone."""
        self.subnets.pop(iface, None)
        self.dns.pop(iface, None)
        self.limits.pop(iface, None)
        self.egress.pop(iface, None)

    def setting(self, uid: int, key: str) -> bool:
        """A user's route setting; auto_restore and reconnect_on_move default to on, route_on_start to off."""
        value = self.user_settings.get(str(uid), {}).get(key)
        return value if isinstance(value, bool) else key in DEFAULT_ON_SETTINGS

    def add_event(self, uid: int, kind: str, iface: str, app: str, name: str, network: Optional[str]) -> Event:
        self.last_event_id += 1
        event = Event(self.last_event_id, uid, kind, iface, app, name, network,
                      time.strftime("%Y-%m-%dT%H:%M:%S+00:00", time.gmtime()))
        self.events = (self.events + [event])[-MAX_EVENTS:]
        return event

    def upsert_saved_route(self, uid: int, iface: str, app: str, restore: bool, network: Optional[str]) -> None:
        self.saved_routes = [r for r in self.saved_routes if not (r.uid == uid and r.iface == iface and r.app == app)]
        self.saved_routes.append(SavedRoute(uid, iface, app, restore, network))
        self.saved_routes = self.saved_routes[-MAX_SAVED_ROUTES:]

    def bindings_for_iface(self, iface: str) -> List[Binding]:
        return [b for b in self.bindings if b.iface == iface]

    def find_binding(self, iface: str, app: str) -> Optional[Binding]:
        """The binding whose route is on lane `iface` (a moved app is on the lane it was moved to)."""
        for b in self.bindings:
            if b.lane == iface and b.app == app:
                return b
        return None

    def find_adoption(self, adopt_id: str) -> Optional[Adoption]:
        for a in self.adoptions:
            if a.id == adopt_id:
                return a
        return None

    def adoptions_for_iface(self, iface: str) -> List[Adoption]:
        return [a for a in self.adoptions if a.iface == iface]


def state_to_dict(state: State) -> Dict[str, Any]:
    """Convert State to a JSON-safe dict."""
    return asdict(state)


def state_from_dict(data: Dict[str, Any]) -> State:
    """Build State from a dict, ignoring unknown keys and defaulting missing ones. Raises ValueError if not a dict."""
    if not isinstance(data, dict):
        raise ValueError("state must be a JSON object")

    subnets: Dict[str, str] = {}
    raw_subnets = data.get("subnets")
    if isinstance(raw_subnets, dict):
        for iface, cidr in raw_subnets.items():
            if (isinstance(iface, str) and _IFACE_NAME_RE.fullmatch(iface) and iface not in (".", "..")
                    and valid_pool_subnet(cidr)):
                subnets[iface] = cidr
            else:
                log.warning("ignoring malformed subnet entry: %r -> %r", iface, cidr)

    bindings: List[Binding] = []
    raw_bindings = data.get("bindings")
    if isinstance(raw_bindings, list):
        for item in raw_bindings:
            binding = _binding_from_dict(item)
            if binding is not None:
                bindings.append(binding)

    adoptions: List[Adoption] = []
    raw_adoptions = data.get("adoptions")
    if isinstance(raw_adoptions, list):
        for item in raw_adoptions:
            adoption = _adoption_from_dict(item)
            if adoption is not None:
                adoptions.append(adoption)

    ip_prev = data.get("ip_forward_prev")
    last_event_id = _to_int(data.get("last_event_id"), 0)
    events = _events_from_list(data.get("events"))
    return State(
        version=_to_int(data.get("version"), 1),
        subnets=subnets,
        bindings=bindings,
        ip_forward_prev=None if ip_prev is None else str(ip_prev),
        adoptions=adoptions,
        dns=_dns_from_dict(data.get("dns")),
        limits=_limits_from_dict(data.get("limits")),
        egress=_egress_from_dict(data.get("egress")),
        user_settings=_user_settings_from_dict(data.get("user_settings")),
        saved_routes=_saved_routes_from_list(data.get("saved_routes")),
        events=events,
        last_event_id=max(last_event_id, max((e.id for e in events), default=0)),
        flow_resets=_flow_resets_from_dict(data.get("flow_resets")),
        arp_prev=_arp_prev_from_dict(data.get("arp_prev")),
    )


_ARP_KNOBS = ("arp_ignore", "arp_announce")
_FORBIDDEN_ARP_IFACES = frozenset({".", "..", "all", "default", "lo"})


def _arp_prev_from_dict(raw: Any) -> Dict[str, Dict[str, str]]:
    found: Dict[str, Dict[str, str]] = {}
    if not isinstance(raw, dict):
        return found
    for iface, knobs in raw.items():
        if (not isinstance(iface, str) or not _IFACE_NAME_RE.fullmatch(iface)
                or iface in _FORBIDDEN_ARP_IFACES or not isinstance(knobs, dict)):
            log.warning("ignoring malformed arp_prev entry: %r -> %r", iface, knobs)
            continue
        clean: Dict[str, str] = {}
        for key, val in knobs.items():
            if key in _ARP_KNOBS and isinstance(val, (str, int)) and not isinstance(val, bool):
                text = str(val).strip()
                if text.isdigit():
                    clean[key] = text
                    continue
            log.warning("ignoring malformed arp_prev knob: %r.%r -> %r", iface, key, val)
        if clean:
            found[iface] = clean
    return found


_FLOW_RESET_KEY_RE = re.compile(r"^(host|ns:ns_[0-9a-f]{8})$")


def _flow_resets_from_dict(raw: Any) -> Dict[str, float]:
    found: Dict[str, float] = {}
    if not isinstance(raw, dict):
        return found
    for key, until in raw.items():
        if (isinstance(key, str) and _FLOW_RESET_KEY_RE.match(key) and isinstance(until, (int, float))
                and not isinstance(until, bool) and until >= 0):
            found[key] = float(until)
        else:
            log.warning("ignoring malformed flow reset entry: %r -> %r", key, until)
    return found


def valid_network_name(value: Any) -> bool:
    """A Wi-Fi network name as stored: 1 to 128 characters, no control characters."""
    return (isinstance(value, str) and 1 <= len(value) <= 128 and value.isprintable()
            and "\x00" not in value)


def _egress_from_dict(raw: Any) -> Dict[str, str]:
    found: Dict[str, str] = {}
    if not isinstance(raw, dict):
        return found
    for iface, dev in raw.items():
        if (isinstance(iface, str) and _IFACE_NAME_RE.fullmatch(iface) and iface not in (".", "..")
                and isinstance(dev, str)
                and (dev in ("", DEFAULT_EGRESS)
                     or (_IFACE_NAME_RE.fullmatch(dev) is not None and dev not in (".", "..")))):
            found[iface] = dev
        else:
            log.warning("ignoring malformed egress entry: %r -> %r", iface, dev)
    return found


def _user_settings_from_dict(raw: Any) -> Dict[str, Dict[str, bool]]:
    found: Dict[str, Dict[str, bool]] = {}
    if not isinstance(raw, dict):
        return found
    for uid, item in raw.items():
        if not (isinstance(uid, str) and uid.isdigit() and isinstance(item, dict)):
            log.warning("ignoring malformed user settings entry: %r", uid)
            continue
        found[uid] = {key: item[key] for key in USER_SETTING_KEYS if isinstance(item.get(key), bool)}
    return found


def _saved_routes_from_list(raw: Any) -> List[SavedRoute]:
    found: List[SavedRoute] = []
    if not isinstance(raw, list):
        return found
    for item in raw[:MAX_SAVED_ROUTES]:
        if not isinstance(item, dict):
            continue
        uid, iface, app = item.get("uid"), item.get("iface"), item.get("app")
        network = item.get("network")
        if (type(uid) is int and uid >= 0 and isinstance(iface, str) and _IFACE_NAME_RE.fullmatch(iface)
                and iface not in (".", "..") and isinstance(app, str) and app.startswith("/")
                and (network is None or valid_network_name(network))):
            restore = item.get("restore")
            found.append(SavedRoute(uid, iface, app, restore if isinstance(restore, bool) else True, network))
        else:
            log.warning("ignoring malformed saved route: %r", item)
    return found


def _events_from_list(raw: Any) -> List[Event]:
    found: List[Event] = []
    if not isinstance(raw, list):
        return found
    for item in raw[-MAX_EVENTS:]:
        if not isinstance(item, dict):
            continue
        ident, uid = item.get("id"), item.get("uid")
        network = item.get("network")
        if (type(ident) is int and ident > 0 and type(uid) is int and uid >= 0
                and item.get("kind") in EVENT_KINDS and isinstance(item.get("iface"), str)
                and isinstance(item.get("app"), str) and (network is None or valid_network_name(network))):
            found.append(Event(ident, uid, item["kind"], item["iface"], item["app"],
                               str(item.get("name") or os.path.basename(item["app"])), network,
                               str(item.get("at") or "")))
        else:
            log.warning("ignoring malformed event: %r", item)
    return found


def _dns_from_dict(raw: Any) -> Dict[str, List[str]]:
    from intermux import dnsconf

    found: Dict[str, List[str]] = {}
    if not isinstance(raw, dict):
        return found
    for iface, servers in raw.items():
        try:
            found[str(iface)] = dnsconf.check_servers(servers)
        except ValueError:
            log.warning("ignoring malformed DNS entry: %r -> %r", iface, servers)
    return found


def _limits_from_dict(raw: Any) -> Dict[str, Dict[str, Optional[float]]]:
    from intermux.system import shaping

    found: Dict[str, Dict[str, Optional[float]]] = {}
    if not isinstance(raw, dict):
        return found
    for iface, item in raw.items():
        try:
            if not isinstance(item, dict):
                raise ValueError("not an object")
            limit = {"down": shaping.check_mbit(item.get("down")), "up": shaping.check_mbit(item.get("up"))}
        except ValueError:
            log.warning("ignoring malformed limit entry: %r -> %r", iface, item)
            continue
        if limit["down"] or limit["up"]:
            found[str(iface)] = limit
    return found


def _to_int(value: Any, default: int) -> int:
    try:
        return int(value)
    except (TypeError, ValueError):
        return default


def _binding_from_dict(item: Any) -> Optional[Binding]:
    if not isinstance(item, dict):
        log.warning("ignoring malformed binding entry: %r", item)
        return None
    missing = [k for k in _REQUIRED_BINDING_KEYS if item.get(k) in (None, "")]
    if missing:
        log.warning("ignoring binding missing %s: %r", ", ".join(missing), item)
        return None
    try:
        table = int(item["table"])
        priority = int(item["priority"])
    except (TypeError, ValueError):
        log.warning("ignoring binding with non-integer table/priority: %r", item)
        return None
    if not valid_pool_subnet(item["subnet"]):
        log.warning("ignoring binding with invalid subnet: %r", item)
        return None
    if not 1 <= table <= _MAX_TABLE or not 1 <= priority <= _MAX_PRIORITY:
        log.warning("ignoring binding with out-of-range table/priority: %r", item)
        return None
    if not _IFACE_NAME_RE.fullmatch(str(item["iface"])) or str(item["iface"]) in (".", ".."):
        log.warning("ignoring binding with invalid interface name: %r", item)
        return None
    if not re.fullmatch(config.NS_NAME_RE, str(item["namespace"])):
        log.warning("ignoring binding with invalid namespace name: %r", item)
        return None
    raw_pid = item.get("pid")
    pid: Optional[int] = None
    if raw_pid is not None and not isinstance(raw_pid, bool):
        try:
            pid = int(raw_pid)
        except (TypeError, ValueError):
            pid = None
        if pid is not None and pid <= 1:
            pid = None
    app = str(item["app"])
    raw_uid = item.get("uid")
    uid = raw_uid if type(raw_uid) is int and raw_uid >= 0 else None
    network = item.get("network")
    moved = item.get("moved_to")
    if not (isinstance(moved, str) and _IFACE_NAME_RE.fullmatch(moved) and moved not in (".", "..")
            and moved != str(item["iface"])):
        moved = None
    return Binding(
        iface=str(item["iface"]),
        app=app,
        app_name=str(item.get("app_name") or os.path.basename(app)),
        namespace=str(item["namespace"]),
        subnet=str(item["subnet"]),
        table=table,
        priority=priority,
        profile_mode=str(item.get("profile_mode") or "default"),
        log_path=str(item.get("log_path") or ""),
        created_at=str(item.get("created_at") or ""),
        pid=pid,
        uid=uid,
        restore=item["restore"] if isinstance(item.get("restore"), bool) else True,
        network=network if valid_network_name(network) else None,
        released=item["released"] if isinstance(item.get("released"), bool) else False,
        moved_to=moved,
    )


_ADOPT_ID_RE = re.compile(r"^[0-9a-f]{8,32}$")
_IFACE_NAME_RE = re.compile(r"^[A-Za-z0-9_.:@-]{1,15}$")
_SLOT_RANGE = (1, 200)   # adopt.SLOT_MIN..SLOT_MAX (not imported: state must not depend on system code)
_REQUIRED_ADOPTION_KEYS = ("id", "iface", "app", "slot", "group", "mark", "table", "priority", "uid")


def _adoption_from_dict(item: Any) -> Optional[Adoption]:
    if not isinstance(item, dict):
        log.warning("ignoring malformed adoption entry: %r", item)
        return None
    missing = [k for k in _REQUIRED_ADOPTION_KEYS if item.get(k) in (None, "")]
    if missing:
        log.warning("ignoring adoption missing %s: %r", ", ".join(missing), item)
        return None
    adopt_id = str(item["id"])
    if not _ADOPT_ID_RE.fullmatch(adopt_id):
        log.warning("ignoring adoption with invalid id: %r", item)
        return None
    try:
        slot = int(item["slot"])
        mark = int(item["mark"])
        table = int(item["table"])
        priority = int(item["priority"])
        if isinstance(item["uid"], bool):
            raise ValueError("uid must be an integer")
        uid = int(item["uid"])
        raw_pids = item.get("pids") or []
        if not isinstance(raw_pids, list):
            raise ValueError("pids must be a list")
        pids = [int(p) for p in raw_pids]
    except (TypeError, ValueError):
        log.warning("ignoring adoption with non-integer fields: %r", item)
        return None
    # The group path, slot and interface are used for cgroup, sysctl and nft paths by the root helper:
    # they must be exactly what InterMux itself would have written for this id.
    if (str(item["group"]) != f"intermux/adopt-{adopt_id}" or not _SLOT_RANGE[0] <= slot <= _SLOT_RANGE[1]
            or not _IFACE_NAME_RE.fullmatch(str(item["iface"])) or str(item["iface"]) in (".", "..")):
        log.warning("ignoring adoption with an invalid group, slot or interface: %r", item)
        return None
    app = str(item["app"])
    raw_origins = item.get("origins")
    origins = {pid: path for pid, path in raw_origins.items()
               if isinstance(pid, str) and pid.isdigit() and isinstance(path, str)} \
        if isinstance(raw_origins, dict) else {}
    return Adoption(
        id=adopt_id,
        iface=str(item["iface"]),
        app=app,
        app_name=str(item.get("app_name") or os.path.basename(app)),
        slot=slot,
        group=str(item["group"]),
        mark=mark,
        table=table,
        priority=priority,
        uid=uid,
        pids=pids,
        created_at=str(item.get("created_at") or ""),
        origins=origins,
        restore=item["restore"] if isinstance(item.get("restore"), bool) else True,
        network=item["network"] if valid_network_name(item.get("network")) else None,
        paused=item["paused"] if isinstance(item.get("paused"), bool) else False,
        egress=(item["egress"] if isinstance(item.get("egress"), str) and _IFACE_NAME_RE.fullmatch(item["egress"])
                and item["egress"] not in (".", "..") else None),
    )


def load_state(path: Path = STATE_FILE) -> State:
    """Load state; missing file gives an empty State. Invalid content is quarantined and gives an empty State."""
    try:
        raw = path.read_bytes()
    except FileNotFoundError:
        return State()
    except OSError as exc:
        # Not moved aside: an unprivileged reader must not disturb the file it cannot read.
        log.warning("cannot read state file %s: %s", path, exc)
        return State()

    try:
        return state_from_dict(json.loads(raw.decode("utf-8")))
    except ValueError as exc:  # JSONDecodeError and UnicodeDecodeError are ValueError subclasses
        _quarantine(path, exc)
        return State()


def _quarantine(path: Path, reason: Exception) -> None:
    dest = path.with_name(f"{path.name}.corrupt-{int(time.time())}")
    try:
        os.replace(path, dest)
    except OSError as exc:
        log.warning("state file %s is invalid (%s) and could not be moved aside: %s", path, reason, exc)
        return
    log.warning("state file %s is invalid (%s); moved to %s", path, reason, dest)


def save_state(state: State, path: Path = STATE_FILE) -> None:
    """Atomically write state as JSON (temp file in the same directory, then os.replace)."""
    path.parent.mkdir(mode=0o755, parents=True, exist_ok=True)
    payload = json.dumps(state_to_dict(state), indent=2, sort_keys=True) + "\n"
    fd, tmp = tempfile.mkstemp(dir=str(path.parent), prefix=f".{path.name}.", suffix=".tmp")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            fh.write(payload)
            fh.flush()
            os.fsync(fh.fileno())
        os.chmod(tmp, 0o644)
        os.replace(tmp, path)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


@contextmanager
def state_lock(path: Path = LOCK_FILE) -> Iterator[None]:
    """Exclusive flock on path for the duration of the block. Blocks until acquired."""
    # Only the root helper and watcher use this directory; other users must not hold their lock.
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    os.chmod(path.parent, 0o700)
    fd = os.open(str(path), os.O_RDWR | os.O_CREAT, 0o600)
    try:
        os.fchmod(fd, 0o600)   # also tighten a lock created by an older version
        fcntl.flock(fd, fcntl.LOCK_EX)
        try:
            yield
        finally:
            fcntl.flock(fd, fcntl.LOCK_UN)
    finally:
        os.close(fd)
