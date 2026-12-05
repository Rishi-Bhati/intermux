"""Route a running app: cgroup v2 membership, nftables marking and policy routing."""

from __future__ import annotations

import logging
import posixpath
import re
from pathlib import Path
from typing import Any, Dict, Iterable, Iterator, List, Optional, Set

from intermux.errors import InterMuxError, MissingToolError, ValidationError
from intermux.system import commands

log = logging.getLogger("intermux.system.adopt")

CGROUP_ROOT = Path("/sys/fs/cgroup")
SYSCTL_CONF_DIR = Path("/proc/sys/net/ipv4/conf")
GROUP_PARENT = "intermux"
SLOT_MIN, SLOT_MAX = 1, 200
MARK_BASE = 0x100
TABLE_BASE = 2000
PRIORITY_BASE = 2000

_ID_RE = re.compile(r"^[0-9a-f]{8,32}$")
_IFACE_RE = re.compile(r"^[A-Za-z0-9_.:@-]{1,15}$")
_TABLE_RE = re.compile(r"^intermux_adopt[0-9]+$")
_NFT_MISSING = ("No such file", "does not exist")
_IP_MISSING = ("No such file", "No such process", "FIB table does not exist",
               "Cannot find device", "does not exist")


def group_rel(adopt_id: str) -> str:
    """Return the relative cgroup path for an adoption id."""
    if not isinstance(adopt_id, str) or not _ID_RE.match(adopt_id):
        raise ValidationError("adoption id must be 8-32 lowercase hex characters")
    return f"{GROUP_PARENT}/adopt-{adopt_id}"


def slot_mark(slot: int) -> int:
    return MARK_BASE + slot


def slot_table(slot: int) -> int:
    return TABLE_BASE + slot


def slot_priority(slot: int) -> int:
    return PRIORITY_BASE + slot


def nft_table_name(slot: int) -> str:
    return f"intermux_adopt{slot}"


def kernel_slots() -> Set[int]:
    """Slots whose nft table is already loaded, whatever the state file says (it may have been lost)."""
    slots: Set[int] = set()
    try:
        names = list_nft_tables()
    except Exception as exc:  # noqa: BLE001 - best effort; nft may be missing or not permitted
        log.debug("cannot list nft tables: %s", exc)
        return slots
    for name in names:
        tail = name[len("intermux_adopt"):]
        if tail.isdigit():
            slots.add(int(tail))
    return slots


def pick_slot(used: Iterable[int]) -> int:
    """Return the lowest free slot in SLOT_MIN..SLOT_MAX."""
    taken = set(used)
    for slot in range(SLOT_MIN, SLOT_MAX + 1):
        if slot not in taken:
            return slot
    raise InterMuxError("no free adoption slot", code="no_slot")


_GROUP_PATH_RE = re.compile(r"^intermux/adopt-[0-9a-f]{8,32}$")


def nft_script(slot: int, group_path: str, iface: str) -> str:
    """Return the nft script that marks the group's packets and masquerades them on iface.

    DNS (port 53) is left unmarked: the host's resolvers (Tailscale's 100.100.100.100, a LAN router, an
    IPv6 server) are often reachable only through their own link, so routing queries out of iface makes
    every lookup fail. Other IPv6 is rejected rather than blackholed so connects fail at once and apps fall
    back to IPv4 instead of hanging; the rejects sit in their own chain so the IPv6 match stays explicit
    when the ruleset is listed and loaded again. Only the original direction of a connection is marked: a
    reply to a connection someone else opened must leave the way the request came in. The mark is copied to
    the connection and restored on replies, so a strict rp_filter checks them against the slot's table.
    The script first deletes any table of the same name, so loading it twice gives the same ruleset."""
    if not isinstance(iface, str) or not _IFACE_RE.match(iface):
        raise ValidationError(f"unsafe interface name: {iface!r}")
    if not isinstance(group_path, str) or not _GROUP_PATH_RE.match(group_path):
        raise ValidationError(f"unsafe cgroup path: {group_path!r}")
    parts = group_path.split("/")
    mark = f"0x{slot_mark(slot):x}"
    name = nft_table_name(slot)
    member = f"socket cgroupv2 level {len(parts)} \"{group_path}\""
    return (
        f"add table inet {name}\n"
        f"delete table inet {name}\n"
        f"table inet {name} {{\n"
        f"  chain reject_ipv6 {{\n"
        f"    meta l4proto tcp reject with tcp reset\n"
        f"    reject with icmpx type admin-prohibited\n"
        f"  }}\n"
        f"  chain output {{\n"
        f"    type route hook output priority mangle; policy accept;\n"
        f"    {member} meta l4proto {{ tcp, udp }} th dport 53 return\n"
        f"    {member} ip6 daddr ::1 return\n"
        f"    {member} meta nfproto ipv6 jump reject_ipv6\n"
        f"    {member} ct direction original meta mark set {mark} ct mark set {mark}\n"
        f"  }}\n"
        f"  chain prerouting {{\n"
        f"    type filter hook prerouting priority mangle; policy accept;\n"
        f"    ct mark {mark} meta mark set {mark}\n"
        f"  }}\n"
        f"  chain postrouting {{\n"
        f"    type nat hook postrouting priority srcnat; policy accept;\n"
        f"    meta mark {mark} oifname \"{iface}\" masquerade\n"
        f"  }}\n"
        f"}}\n"
    )


def _group_dir(rel: str) -> Path:
    # The path also comes back from the state file; never let it point outside InterMux's own groups.
    if not isinstance(rel, str) or not _GROUP_PATH_RE.match(rel):
        raise ValidationError(f"unsafe cgroup path: {rel!r}")
    return Path(CGROUP_ROOT) / rel


def read_group_pids(group_rel: str) -> List[int]:
    """Return pids listed in the group's cgroup.procs; [] if the group is gone."""
    pids = read_group_pids_or_none(group_rel)
    return pids if pids is not None else []


def read_group_pids_or_none(group_rel: str) -> Optional[List[int]]:
    """Pids in the group; [] when the group no longer exists; None when it exists but cannot be read
    (callers must then treat the adoption as still alive rather than tear it down)."""
    procs = _group_dir(group_rel) / "cgroup.procs"
    try:
        text = procs.read_text()
    except FileNotFoundError:
        return []
    except OSError as exc:
        log.warning("cannot read %s: %s", procs, exc)
        return None
    return [int(t) for t in text.split() if t.isdigit()]


def pid_group(pid: int) -> Optional[str]:
    """The InterMux adoption group pid belongs to (e.g. "intermux/adopt-0123abcd"), or None."""
    try:
        with open(f"/proc/{pid}/cgroup", "r", encoding="utf-8", errors="replace") as fh:
            for line in fh:
                if line.startswith("0::/"):
                    path = line[len("0::/"):].strip()
                    return path if _GROUP_PATH_RE.match(path) else None
    except OSError:
        return None
    return None


def parse_cgroup_v2_path(text: str) -> Optional[str]:
    """Return the unified hierarchy path from /proc/<pid>/cgroup, if present."""
    for line in text.splitlines():
        if line.startswith("0::"):
            return line[3:]
    return None


def read_cgroup_path(pid: int, proc_dir: str = "/proc") -> Optional[str]:
    """Read a process's cgroup v2 path; vanished or unreadable processes give None."""
    try:
        with open(Path(proc_dir) / str(pid) / "cgroup", encoding="utf-8", errors="replace") as fh:
            return parse_cgroup_v2_path(fh.read())
    except OSError:
        return None


def safe_release_target(path: Optional[str], uid: int) -> Optional[str]:
    """Accept only normalized paths within the owner's slice, outside InterMux groups."""
    if (not isinstance(path, str) or not isinstance(uid, int) or isinstance(uid, bool) or uid < 0
            or not path.startswith(f"/user.slice/user-{uid}.slice/")
            or posixpath.normpath(path) != path or ".." in path.split("/") or "\x00" in path):
        return None
    # Reject InterMux parents even when nested within a user's slice.
    if f"/{GROUP_PARENT}/" in path + "/":
        return None
    return path


def forget_marked_connections(slot: int) -> None:
    """Delete conntrack entries carrying the slot's mark (needs the conntrack tool; skipped without it)."""
    conntrack = commands.which("conntrack")
    if not conntrack:
        return
    for family in ("ipv4", "ipv6"):
        commands.run([conntrack, "-D", "-f", family, "--mark", str(slot_mark(slot))],
                     tolerate=("0 flow entries", "No such file", "not found"))


def ensure_group(group_rel: str) -> None:
    """Create the parent and group cgroup directories if missing; cgroup v2 is required."""
    if not (Path(CGROUP_ROOT) / "cgroup.controllers").exists():
        raise InterMuxError("cgroup v2 is required to route a running app", code="cgroup_v1")
    (Path(CGROUP_ROOT) / GROUP_PARENT).mkdir(mode=0o755, exist_ok=True)
    _group_dir(group_rel).mkdir(mode=0o755, exist_ok=True)


def _write_pid(procs_file: Path, pid: int) -> bool:
    try:
        with open(procs_file, "w") as fh:
            fh.write(str(pid))
        return True
    except OSError as exc:
        log.debug("cannot move pid %d to %s: %s", pid, procs_file, exc)
        return False


def move_pids(group_rel: str, pids: Iterable[int]) -> List[int]:
    """Move pids into the group; pids that vanished are skipped. Returns the pids moved."""
    procs_file = _group_dir(group_rel) / "cgroup.procs"
    return [pid for pid in pids if _write_pid(procs_file, pid)]


def _create_release_leaf(path: Path, created: Optional[List[Path]] = None) -> bool:
    """Create just one cgroup below an existing parent, or reuse an existing leaf."""
    try:
        if not path.parent.is_dir():
            return False
        path.mkdir(mode=0o755)
        if created is not None:
            created.append(path)
    except FileExistsError:
        return path.is_dir()
    except OSError as exc:
        log.debug("cannot create release cgroup %s: %s", path, exc)
        return False
    return True


def _release_targets(group_rel: str, pid: int, origins: Dict[str, str],
                     uid: Optional[int], created: Optional[List[Path]] = None) -> Iterator[Path]:
    """Yield safe candidates in order, creating fallback leaves only when needed."""
    own = safe_release_target(origins.get(str(pid)), uid)
    targets: List[str] = []
    for origin in ([own] if own is not None else []) + list(origins.values()):
        target = safe_release_target(origin, uid)
        if target is not None and target not in targets:
            targets.append(target)
    for target in targets:
        path = Path(CGROUP_ROOT) / target.lstrip("/")
        if path.is_dir():
            yield path

    # Empty systemd scopes vanish. Recreate one level; parents with controllers reject pids with EBUSY,
    # so fall back to a leaf under the user's app.slice rather than putting processes in a parent slice.
    recreate = own or (targets[0] if targets else None)
    if recreate is not None:
        path = Path(CGROUP_ROOT) / recreate.lstrip("/")
        if not path.is_dir() and _create_release_leaf(path, created):
            yield path
    fallback = safe_release_target(
        f"/user.slice/user-{uid}.slice/user@{uid}.service/app.slice/"
        f"intermux-released-{posixpath.basename(group_rel)}", uid)
    if fallback is not None:
        path = Path(CGROUP_ROOT) / fallback.lstrip("/")
        if _create_release_leaf(path, created):
            yield path


def release_group(group_rel: str, pids: Iterable[int] = (), origins: Optional[Dict[str, str]] = None,
                  uid: Optional[int] = None) -> List[int]:
    """Return members to their owner's original scopes; never escape the user's slice."""
    wanted: List[int] = []
    for pid in list(pids) + read_group_pids(group_rel):
        if pid not in wanted:
            wanted.append(pid)
    origins = origins or {}
    moved: List[int] = []
    created: List[Path] = []
    for pid in wanted:
        for target in _release_targets(group_rel, pid, origins, uid, created):
            if _write_pid(target / "cgroup.procs", pid):
                moved.append(pid)
                break
        else:
            log.warning("leaving pid %d in %s: no writable safe release cgroup", pid, group_rel)
    # A pid that exited mid-release leaves a leaf this call created empty. The kernel refuses to remove a
    # cgroup that still has processes, so removing every one we created only drops the empty ones.
    for leaf in created:
        try:
            leaf.rmdir()
        except OSError:
            pass
    if read_group_pids_or_none(group_rel) == []:
        try:
            _group_dir(group_rel).rmdir()
        except OSError as exc:
            log.debug("cannot remove group %s: %s", group_rel, exc)
    return moved


def _nft_bin() -> str:
    path = commands.which("nft")
    if not path:
        raise MissingToolError("nft is not installed")
    return path


def _ip_bin() -> str:
    return commands.ip_bin()


NFT_UNSUPPORTED = ("routing a running app needs Linux 5.13 or newer and nftables 0.9.8 or newer, which can "
                   "match the cgroup v2 path of a socket")


def apply_nft(slot: int, group_path: str, iface: str) -> None:
    """Load the marking table for the slot."""
    script = nft_script(slot, group_path, iface)
    result = commands.run([_nft_bin(), "-f", "-"], input_text=script)
    if not result.ok:
        detail = result.stderr.strip()
        if "cgroupv2" in detail or "socket" in detail and "not supported" in detail.lower():
            raise InterMuxError(f"{NFT_UNSUPPORTED} ({detail.splitlines()[0] if detail else 'nft failed'})",
                                code="nft_unsupported")
        raise InterMuxError(f"nft could not load the routing rules: {detail or 'unknown error'}",
                            code="nft_failed")


def delete_nft(slot: int) -> None:
    """Delete the slot's nft table; a missing table is fine."""
    nft = commands.which("nft")
    if not nft:
        return
    commands.run_checked([nft, "delete", "table", "inet", nft_table_name(slot)],
                         tolerate=_NFT_MISSING)


def list_nft_tables() -> List[str]:
    """Return names of intermux_adopt<N> tables currently loaded."""
    nft = commands.which("nft")
    if not nft:
        return []
    data = commands.json_cmd([nft, "-j", "list", "tables"])
    names: List[str] = []
    items = data.get("nftables", []) if isinstance(data, dict) else []
    for item in items:
        table = item.get("table") if isinstance(item, dict) else None
        name = table.get("name") if isinstance(table, dict) else None
        if isinstance(name, str) and _TABLE_RE.match(name) and name not in names:
            names.append(name)
    return names


_ROUTE_METRIC = 100          # the interface default; wins while the link is up
_BLACKHOLE_METRIC = 1000     # kill switch: drop instead of falling through to the main table
_V6_MISSING = _IP_MISSING + ("Address family not supported", "Operation not supported",
                             "Protocol not supported", "RTNETLINK answers: Not supported")


def rule_args(slot: int, family: int = 4, action: str = "add") -> List[str]:
    """argv (without the ip binary) for the slot's fwmark rule; family 6 adds the `-6` flag."""
    argv = ["-6"] if family == 6 else []
    return argv + ["rule", action, "fwmark", hex(slot_mark(slot)), "lookup", str(slot_table(slot)),
                   "priority", str(slot_priority(slot))]


def route_commands(slot: int, iface: str, gateway: Optional[str]) -> List[List[str]]:
    """argv lists (without the ip binary) that fill the slot's tables: IPv4 interface default at metric 100,
    IPv4 unreachable fallback at metric 1000, and an IPv6 unreachable default (no IPv6 leak)."""
    table = str(slot_table(slot))
    route = ["route", "replace", "default"]
    if gateway:
        route += ["via", gateway]
    route += ["dev", iface, "table", table, "metric", str(_ROUTE_METRIC)]
    return [
        route,
        ["route", "replace", "unreachable", "default", "metric", str(_BLACKHOLE_METRIC), "table", table],
        ["-6", "route", "replace", "unreachable", "default", "table", table],
    ]


def _has_rule(data: Any, slot: int) -> bool:
    if not isinstance(data, list):
        return False
    mark = slot_mark(slot)
    for rule in data:
        if not isinstance(rule, dict):
            continue
        try:
            fw = int(str(rule.get("fwmark", "")).split("/")[0], 0)
        except ValueError:
            continue
        if (fw == mark and str(rule.get("table")) == str(slot_table(slot))
                and rule.get("priority") == slot_priority(slot)):
            return True
    return False


def _rule_exists(slot: int, family: int = 4) -> bool:
    argv = [_ip_bin()] + (["-6"] if family == 6 else []) + ["-j", "rule", "show"]
    return _has_rule(commands.json_cmd(argv), slot)


def table_ok(routes: Any, iface: str, gateway: Optional[str]) -> bool:
    """True when `ip -j route show table T` holds the interface default and the unreachable fallback."""
    if not isinstance(routes, list):
        return False
    have_iface = have_fallback = False
    for r in routes:
        if not isinstance(r, dict) or r.get("dst") != "default":
            continue
        metric = r.get("metric")
        if r.get("type") == "unreachable":
            # A fallback with a lower metric than the interface route would win the lookup and blackhole the app.
            if metric in (None, _BLACKHOLE_METRIC):
                have_fallback = True
        elif (r.get("dev") == iface and (r.get("gateway") or None) == (gateway or None)
              and metric in (None, _ROUTE_METRIC)):
            have_iface = True
    return have_iface and have_fallback


def enable_src_valid_mark(iface: str) -> bool:
    """Let rp_filter use the packet mark on iface, so replies restored to the slot's mark pass the reverse
    path check (strict rp_filter otherwise drops them when the main table's default is another link).
    Per interface, and re-applied on refresh: the setting is lost when the interface is recreated."""
    if not isinstance(iface, str) or not _IFACE_RE.match(iface) or iface in (".", ".."):
        raise ValidationError(f"unsafe interface name: {iface!r}")
    knob = Path(SYSCTL_CONF_DIR) / iface / "src_valid_mark"
    try:
        knob.write_text("1")
        return knob.read_text().strip() == "1"
    except OSError as exc:
        log.warning("cannot enable src_valid_mark on %s: %s", iface, exc)
        return False


def _v6_step(argv: List[str]) -> None:
    """Run an IPv6 command; a host without IPv6 support has nothing to leak, so that is not an error."""
    commands.run_checked(argv, tolerate=_V6_MISSING)


def apply_policy(slot: int, iface: str, gateway: Optional[str]) -> List[str]:
    """Install the fwmark rules (IPv4, plus an IPv6 blackhole) and the slot's routes. Safe to repeat.
    Returns user-facing warnings."""
    if not isinstance(iface, str) or not _IFACE_RE.match(iface):
        raise ValidationError(f"unsafe interface name: {iface!r}")
    warnings: List[str] = []
    if not enable_src_valid_mark(iface):
        warnings.append(f"could not set src_valid_mark on {iface}; with strict reverse-path filtering, "
                        "replies to this app may be dropped")
    ip = _ip_bin()
    if not _rule_exists(slot):
        commands.run_checked([ip] + rule_args(slot))
    for argv in route_commands(slot, iface, gateway):
        if argv[0] == "-6":
            _v6_step([ip] + argv)
        else:
            commands.run_checked([ip] + argv)
    try:
        v6_rule = _rule_exists(slot, 6)
    except Exception as exc:  # noqa: BLE001 - IPv6 may be disabled
        log.warning("cannot list IPv6 rules: %s", exc)
        return warnings
    if not v6_rule:
        _v6_step([ip] + rule_args(slot, 6))
    return warnings


def _ipv6_rules_available() -> bool:
    """False on hosts where IPv6 policy rules cannot exist (IPv6 disabled), so their absence is not a fault."""
    try:
        commands.json_cmd([_ip_bin(), "-6", "-j", "rule", "show"])
        return True
    except Exception:  # noqa: BLE001
        return False


def refresh_policy(slot: int, iface: str, gateway: Optional[str]) -> bool:
    """Re-add the slot's routes and rules when the kernel dropped them (link flap). True if it re-applied."""
    ip = _ip_bin()
    try:
        routes = commands.json_cmd([ip, "-j", "route", "show", "table", str(slot_table(slot))])
        healthy = (table_ok(routes, iface, gateway) and _rule_exists(slot)
                   and (_rule_exists(slot, 6) or not _ipv6_rules_available()))
    except Exception as exc:  # noqa: BLE001
        log.warning("cannot inspect adoption table %d: %s", slot_table(slot), exc)
        return False
    if healthy:
        return False
    apply_policy(slot, iface, gateway)
    return True


def pause_policy(slot: int) -> None:
    """Block the slot's traffic without releasing the app: drop the interface default so only the unreachable
    fallback is left. The fwmark rule and the marking stay. apply_policy puts the default back."""
    ip = _ip_bin()
    table = str(slot_table(slot))
    commands.run_checked([ip, "route", "replace", "unreachable", "default", "metric", str(_BLACKHOLE_METRIC),
                          "table", table])
    routes = commands.json_cmd([ip, "-j", "route", "show", "table", table])
    for r in routes if isinstance(routes, list) else []:
        if isinstance(r, dict) and r.get("dst") == "default" and r.get("type") != "unreachable":
            argv = [ip, "route", "del", "default"]
            if r.get("gateway"):
                argv += ["via", str(r["gateway"])]
            if r.get("dev"):
                argv += ["dev", str(r["dev"])]
            if isinstance(r.get("metric"), int):
                argv += ["metric", str(r["metric"])]
            commands.run_checked(argv + ["table", table], tolerate=_IP_MISSING)


def refresh_adoptions(adoptions: Iterable[Any], interfaces: Any) -> List[int]:
    """Refresh every adoption whose interface is present and bindable. `interfaces` maps name -> object with
    `.bindable` and `.gateways`. Down interfaces stay on the unreachable fallback. Returns refreshed slots."""
    done: List[int] = []
    for a in adoptions:
        if getattr(a, "paused", False) is True:
            continue        # its network is away: the watcher's restore pass decides when it goes on
        egress = getattr(a, "egress", None)
        dev = egress if isinstance(egress, str) and egress else a.iface
        interface = interfaces.get(dev)
        if interface is None or not getattr(interface, "bindable", False):
            continue
        gateways = getattr(interface, "gateways", None) or []
        try:
            if refresh_policy(a.slot, dev, gateways[0] if gateways else None):
                done.append(a.slot)
                log.info("re-added the adoption route for %s", a.iface)
        except Exception as exc:  # noqa: BLE001 - one bad adoption must not stop the rest
            log.warning("cannot refresh adoption %s: %s", a.slot, exc)
    return done


def remove_policy(slot: int) -> None:
    """Remove the slot's ip rules (IPv4 and IPv6) and flush its tables; missing entries are fine."""
    ip = _ip_bin()
    table = str(slot_table(slot))
    commands.run_checked([ip] + rule_args(slot, 4, "del"), tolerate=_IP_MISSING)
    commands.run_checked([ip, "route", "flush", "table", table], tolerate=_IP_MISSING)
    commands.run_checked([ip] + rule_args(slot, 6, "del"), tolerate=_V6_MISSING)
    commands.run_checked([ip, "-6", "route", "flush", "table", table], tolerate=_V6_MISSING)


def leftover_rules(rules: Any) -> List[dict]:
    """Filter `ip -j rule show` output to InterMux adoption rules (priority 2001..2200, fwmark 0x101..0x1c8)."""
    found: List[dict] = []
    if not isinstance(rules, list):
        return found
    for rule in rules:
        if not isinstance(rule, dict):
            continue
        try:
            prio = int(rule.get("priority"))
            fw = int(str(rule.get("fwmark", "")).split("/")[0], 0)
        except (TypeError, ValueError):
            continue
        if (PRIORITY_BASE + SLOT_MIN <= prio <= PRIORITY_BASE + SLOT_MAX
                and MARK_BASE + SLOT_MIN <= fw <= MARK_BASE + SLOT_MAX):
            found.append(rule)
    return found


def _sweep_v6() -> None:
    """Delete leftover IPv6 adoption rules and flush their tables; listed separately so they go even when
    the IPv4 rule is already gone. Never raises."""
    ip = _ip_bin()
    try:
        rules = leftover_rules(commands.json_cmd([ip, "-6", "-j", "rule", "show"]))
    except Exception as exc:  # noqa: BLE001 - IPv6 may be disabled
        log.debug("cannot list IPv6 rules: %s", exc)
        return
    for rule in rules:
        try:
            fw = int(str(rule["fwmark"]).split("/")[0], 0)
            prio = int(rule["priority"])
            table = int(str(rule.get("table")))
            _v6_step([ip, "-6", "rule", "del", "fwmark", hex(fw), "lookup", str(table), "priority", str(prio)])
            if TABLE_BASE + SLOT_MIN <= table <= TABLE_BASE + SLOT_MAX:
                _v6_step([ip, "-6", "route", "flush", "table", str(table)])
        except Exception as exc:  # noqa: BLE001
            log.warning("cannot delete leftover IPv6 rule %r: %s", rule, exc)


def sweep_leftovers() -> None:
    """Remove adoption ip rules, their route tables and empty cgroups that survive without state. Never raises."""
    ip = _ip_bin()
    tables: Set[int] = set()
    try:
        rules = leftover_rules(commands.json_cmd([ip, "-j", "rule", "show"]))
    except Exception as exc:  # noqa: BLE001 - best effort
        log.warning("cannot list ip rules: %s", exc)
        rules = []
    for rule in rules:
        try:
            fw = int(str(rule["fwmark"]).split("/")[0], 0)
            prio = int(rule["priority"])
            table = int(str(rule.get("table")))
            commands.run_checked([ip, "rule", "del", "fwmark", hex(fw), "lookup", str(table),
                                  "priority", str(prio)], tolerate=_IP_MISSING)
            if TABLE_BASE + SLOT_MIN <= table <= TABLE_BASE + SLOT_MAX:
                tables.add(table)
        except Exception as exc:  # noqa: BLE001
            log.warning("cannot delete leftover rule %r: %s", rule, exc)
    # Flush only tables no remaining rule refers to.
    try:
        still_used = {str(r.get("table")) for r in commands.json_cmd([ip, "-j", "rule", "show"])
                      if isinstance(r, dict)}
    except Exception as exc:  # noqa: BLE001
        log.warning("cannot re-list ip rules: %s", exc)
        still_used = set()
    for table in sorted(tables):
        if str(table) in still_used:
            continue
        try:
            commands.run_checked([ip, "route", "flush", "table", str(table)], tolerate=_IP_MISSING)
        except Exception as exc:  # noqa: BLE001
            log.warning("cannot flush table %d: %s", table, exc)
    _sweep_v6()
    try:
        for d in sorted((Path(CGROUP_ROOT) / GROUP_PARENT).glob("adopt-*")):
            try:
                d.rmdir()
            except OSError as exc:
                log.debug("cannot remove %s: %s", d, exc)
    except OSError as exc:
        log.debug("cannot scan cgroups: %s", exc)
    try:
        (Path(CGROUP_ROOT) / GROUP_PARENT).rmdir()   # only succeeds once no adoption group is left
    except OSError:
        pass
