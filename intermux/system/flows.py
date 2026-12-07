"""End an app's open connections when its route moves, so it reconnects on the new network.

A move changes where new packets leave, but an open connection keeps its old source address and its NAT
entry: it hangs, or keeps showing the old network's address until it closes. When the user has
"Reconnect open connections when moving an app" on, the open connections are ended instead, the way the
Android edition does it: TCP gets a reset, and UDP (QUIC) gets an ICMP port unreachable for the old flow, so
the app drops the connection and opens a new one on the new route.

How, for the connections that exist at the moment of the move:

1. A short nft table rejects those flows only. Sets hold their local endpoints with a timeout, so the window
   ends by itself and new connections (other local ports) pass at once. The packets of an old TCP flow get a
   reset, those of an old UDP flow an ICMP port unreachable.
2. `ss -K` aborts the TCP sockets (and connected UDP sockets) now, without waiting for the app to send.
   Kernels built without socket destroy skip this; the reject still ends the flow when the app sends.
3. `conntrack -D` removes their tracking entries (and the old NAT mapping) when the tool is installed.

An adopted app lives in the host's network namespace: its table is `inet intermux_reset` on the host.
A namespace app gets the same table inside its namespace. Each caller catches InterMuxError: a failed reset
never fails the move itself.
"""

from __future__ import annotations

import ipaddress
import logging
import re
from dataclasses import dataclass, field
from pathlib import Path
from typing import Dict, Iterable, List, Optional, Sequence, Set, Tuple

from intermux.errors import InterMuxError, MissingToolError
from intermux.system import commands

log = logging.getLogger("intermux.system.flows")

WINDOW = 120                        # seconds the old flows are rejected
TABLE = "intermux_reset"            # the host table and the table inside each namespace
KILL_BATCH = 20                     # sockets per `ss -K` call
_PORT_RANGE_FILE = Path("/proc/sys/net/ipv4/ip_local_port_range")
_TCP_LIVE = frozenset({"ESTAB", "SYN-SENT", "SYN-RECV", "FIN-WAIT-1", "FIN-WAIT-2", "CLOSE-WAIT",
                       "LAST-ACK", "CLOSING"})
_PID_RE = re.compile(r"pid=(\d+)")
_NS_RE = re.compile(r"^ns_[0-9a-f]{8}$")
_NFT_MISSING = ("No such file", "does not exist", "No such table")
_SS_UNSUPPORTED = ("not supported", "Operation not permitted", "Invalid argument")
_CONNTRACK_NONE = ("0 flow entries", "No such file", "not found")

Addr = Tuple[str, int]


@dataclass(frozen=True)
class Sock:
    proto: str                # "tcp" | "udp"
    state: str
    laddr: str                # "" for a wildcard bind
    lport: int
    raddr: str                # "" when not connected
    rport: int
    pids: Tuple[int, ...] = ()


@dataclass
class FlowSet:
    """What to reject and abort, sorted into the shapes the nft sets and the tools take."""
    tcp: Set[Tuple[str, int, str, int]] = field(default_factory=set)         # laddr, lport, raddr, rport
    udp_connected: Set[Tuple[str, int, str, int]] = field(default_factory=set)
    udp_local: Set[Addr] = field(default_factory=set)                        # bound to a specific address
    udp_ports: Set[int] = field(default_factory=set)                         # bound to any address

    def empty(self) -> bool:
        return not (self.tcp or self.udp_connected or self.udp_local or self.udp_ports)

    def count(self) -> int:
        return len(self.tcp) + len(self.udp_connected | {(a, p, "", 0) for a, p in self.udp_local}) \
            + len(self.udp_ports)


@dataclass
class ResetResult:
    flows: int = 0
    aborted: bool = False                 # ss -K ran and the kernel accepted it
    warnings: List[str] = field(default_factory=list)


# ---------------------------------------------------------------------------
# Reading the sockets
# ---------------------------------------------------------------------------

def _split_endpoint(text: str) -> Optional[Tuple[str, int]]:
    """"1.2.3.4:80", "[2001:db8::1]:80", "fe80::1%wlan0:5353" or "*:80" as (address, port); None if odd."""
    host, sep, port = text.rpartition(":")
    if not sep:
        return None
    host = host.strip("[]").split("%", 1)[0]
    if port == "*":
        port = "0"
    if not port.isdigit() or int(port) > 65535:
        return None
    if host in ("*", ""):
        return "", int(port)
    try:
        ip = ipaddress.ip_address(host)
    except ValueError:
        return None
    if isinstance(ip, ipaddress.IPv6Address) and ip.ipv4_mapped is not None:
        ip = ip.ipv4_mapped
    return ("" if ip.is_unspecified else str(ip)), int(port)


def parse_ss(text: str) -> List[Sock]:
    """Parse the output of `ss -tuanH` (with `-p` the owning pids are read too)."""
    found: List[Sock] = []
    for line in text.splitlines():
        fields = line.split(None, 6)
        if len(fields) < 6 or fields[0] not in ("tcp", "udp"):
            continue
        local, peer = _split_endpoint(fields[4]), _split_endpoint(fields[5])
        if local is None or peer is None:
            continue
        pids = tuple(sorted({int(p) for p in _PID_RE.findall(fields[6] if len(fields) > 6 else "")}))
        found.append(Sock(fields[0], fields[1], local[0], local[1], peer[0], peer[1], pids))
    return found


def _ephemeral_range() -> Tuple[int, int]:
    try:
        low, high = _PORT_RANGE_FILE.read_text().split()[:2]
        return int(low), int(high)
    except (OSError, ValueError):
        return 32768, 60999


def _skip(addr: str) -> bool:
    """Addresses whose traffic a route move does not touch: this host, and multicast."""
    if not addr:
        return False
    ip = ipaddress.ip_address(addr)
    return ip.is_loopback or ip.is_multicast


def classify(socks: Iterable[Sock], ephemeral: Optional[Tuple[int, int]] = None) -> FlowSet:
    """Pick the sockets that should be reset: connections that leave this host (not to loopback, not DNS),
    and unconnected UDP sockets on an ephemeral port (a QUIC client; fixed ports belong to servers)."""
    low, high = ephemeral or _ephemeral_range()
    flows = FlowSet()
    for s in socks:
        if _skip(s.laddr) or _skip(s.raddr) or s.rport == 53 or s.lport == 0:
            continue
        if s.proto == "tcp":
            if s.state in _TCP_LIVE and s.raddr:
                flows.tcp.add((s.laddr, s.lport, s.raddr, s.rport))
        elif s.raddr:
            if s.laddr:
                flows.udp_connected.add((s.laddr, s.lport, s.raddr, s.rport))
        elif low <= s.lport <= high:
            if s.laddr:
                flows.udp_local.add((s.laddr, s.lport))
            else:
                flows.udp_ports.add(s.lport)
    return flows


def host_sockets(pids: Iterable[int]) -> List[Sock]:
    """The open sockets of these pids in the host's network namespace (needs root for the owners)."""
    wanted = set(pids)
    if not wanted:
        return []
    result = commands.run([_ss_bin(), "-tuanHp"], timeout=15.0)
    if not result.ok:
        raise InterMuxError(f"ss could not list the sockets: {result.stderr.strip() or 'unknown error'}",
                            code="reset_failed")
    return [s for s in parse_ss(result.stdout) if wanted & set(s.pids)]


def namespace_sockets(ns: str) -> List[Sock]:
    """Every open socket inside the namespace."""
    _check_ns(ns)
    result = commands.run([commands.ip_bin(), "netns", "exec", ns, _ss_bin(), "-tuanH"], timeout=15.0)
    if not result.ok:
        raise InterMuxError(f"ss could not list the sockets in {ns}: {result.stderr.strip() or 'unknown error'}",
                            code="reset_failed")
    return parse_ss(result.stdout)


# ---------------------------------------------------------------------------
# The nft window
# ---------------------------------------------------------------------------

def _fam(addr: str) -> int:
    return ipaddress.ip_address(addr).version


def _checked(addr: str) -> str:
    return str(ipaddress.ip_address(addr))


def reset_script(flows: FlowSet, window: int = WINDOW) -> str:
    """The nft script that adds the flows to the reject sets (creating the table, sets and chain if needed;
    loading it again keeps what is already there). Every element times out after `window` seconds."""
    sets = {
        "tcp4": "ipv4_addr . inet_service . ipv4_addr . inet_service",
        "tcp6": "ipv6_addr . inet_service . ipv6_addr . inet_service",
        "udp4": "ipv4_addr . inet_service",
        "udp6": "ipv6_addr . inet_service",
        "ports": "inet_service",
    }
    elements: Dict[str, List[str]] = {name: [] for name in sets}
    for laddr, lport, raddr, rport in sorted(flows.tcp):
        elements[f"tcp{_fam(laddr)}"].append(f"{_checked(laddr)} . {int(lport)} . {_checked(raddr)} . {int(rport)}")
    for laddr, lport in sorted(flows.udp_local | {(a, p) for a, p, _r, _q in flows.udp_connected}):
        elements[f"udp{_fam(laddr)}"].append(f"{_checked(laddr)} . {int(lport)}")
    for port in sorted(flows.udp_ports):
        elements["ports"].append(str(int(port)))
    unreachable = "reject with icmpx type port-unreachable"
    lines = [f"add table inet {TABLE}"]
    for name, kind in sets.items():
        lines.append(f"add set inet {TABLE} {name} {{ type {kind}; flags timeout; }}")
    lines += [
        f"add chain inet {TABLE} output {{ type filter hook output priority raw; policy accept; }}",
        f"flush chain inet {TABLE} output",
        f"add rule inet {TABLE} output meta l4proto tcp ip saddr . tcp sport . ip daddr . tcp dport @tcp4 reject with tcp reset",
        f"add rule inet {TABLE} output meta l4proto tcp ip6 saddr . tcp sport . ip6 daddr . tcp dport @tcp6 reject with tcp reset",
        f"add rule inet {TABLE} output meta l4proto udp ip saddr . udp sport @udp4 {unreachable}",
        f"add rule inet {TABLE} output meta l4proto udp ip6 saddr . udp sport @udp6 {unreachable}",
        f"add rule inet {TABLE} output meta l4proto udp udp sport @ports {unreachable}",
    ]
    for name, items in elements.items():
        if items:
            body = ", ".join(f"{item} timeout {int(window)}s" for item in items)
            lines.append(f"add element inet {TABLE} {name} {{ {body} }}")
    return "\n".join(lines) + "\n"


def _nft_bin() -> str:
    path = commands.which("nft")
    if not path:
        raise MissingToolError("nft is not installed")
    return path


def _ss_bin() -> str:
    path = commands.which("ss")
    if not path:
        raise MissingToolError("ss is not installed")
    return path


def _check_ns(ns: str) -> None:
    if not isinstance(ns, str) or not _NS_RE.match(ns):
        raise InterMuxError(f"unsafe namespace name: {ns!r}", code="reset_failed")


def _netns_argv(ns: Optional[str], argv: Sequence[str]) -> List[str]:
    if ns is None:
        return list(argv)
    _check_ns(ns)
    return [commands.ip_bin(), "netns", "exec", ns, *argv]


def load_window(flows: FlowSet, ns: Optional[str] = None, window: int = WINDOW) -> None:
    """Load the reject window on the host, or inside namespace `ns`."""
    result = commands.run(_netns_argv(ns, [_nft_bin(), "-f", "-"]), input_text=reset_script(flows, window))
    if not result.ok:
        detail = result.stderr.strip().splitlines()
        raise InterMuxError("nft could not load the reject window for open connections: "
                            + (detail[0] if detail else "unknown error"), code="reset_failed")


def drop_window(ns: Optional[str] = None) -> None:
    """Delete the reject table; a missing table, namespace or nft is fine."""
    nft = commands.which("nft")
    if not nft:
        return
    commands.run(_netns_argv(ns, [nft, "delete", "table", "inet", TABLE]), tolerate=_NFT_MISSING + ("Cannot open network namespace",))


# ---------------------------------------------------------------------------
# Aborting and forgetting
# ---------------------------------------------------------------------------

def _endpoint(addr: str, port: int) -> str:
    return f"[{addr}]:{port}" if ":" in addr else f"{addr}:{port}"


def kill_expression(items: Iterable[Tuple[str, int, str, int]]) -> str:
    """The `ss` filter that matches exactly these connections."""
    return " or ".join(f"( src {_endpoint(a, p)} and dst {_endpoint(b, q)} )" for a, p, b, q in sorted(items))


def abort_sockets(flows: FlowSet, ns: Optional[str] = None) -> bool:
    """Abort the TCP and connected UDP sockets with `ss -K`. False when the kernel cannot destroy sockets
    (the reject window still ends their flows when they send)."""
    ss = _ss_bin()
    ok = True
    for flag, items in (("-tn", sorted(flows.tcp)), ("-un", sorted(flows.udp_connected))):
        for start in range(0, len(items), KILL_BATCH):
            expr = kill_expression(items[start:start + KILL_BATCH])
            result = commands.run(_netns_argv(ns, [ss, "-K", flag, expr]), tolerate=_SS_UNSUPPORTED)
            if not result.ok or any(word in result.stderr for word in _SS_UNSUPPORTED):
                ok = False
    return ok


def forget_flows(flows: FlowSet) -> int:
    """Delete the connection-tracking entries of the connections (the old NAT mapping goes with them).
    The host tracks them, also those of a namespace; nothing happens without the conntrack tool."""
    conntrack = commands.which("conntrack")
    if not conntrack:
        return 0
    done = 0
    for proto, items in (("tcp", flows.tcp), ("udp", flows.udp_connected)):
        for laddr, lport, raddr, rport in sorted(items):
            result = commands.run([conntrack, "-D", "-f", "ipv6" if ":" in laddr else "ipv4", "-p", proto,
                                   "--orig-src", laddr, "--orig-port-src", str(lport),
                                   "--orig-dst", raddr, "--orig-port-dst", str(rport)],
                                  tolerate=_CONNTRACK_NONE)
            done += 1 if result.ok else 0
    return done


# ---------------------------------------------------------------------------
# The two entry points
# ---------------------------------------------------------------------------

def _reset(flows: FlowSet, ns: Optional[str]) -> ResetResult:
    result = ResetResult(flows=flows.count())
    if flows.empty():
        return result
    load_window(flows, ns)
    try:
        result.aborted = abort_sockets(flows, ns)
    except InterMuxError as exc:
        result.warnings.append(exc.message)
    forget_flows(flows)
    return result


def reset_host_flows(pids: Iterable[int]) -> ResetResult:
    """End the open connections of an adopted app (its pids run in the host's namespace)."""
    return _reset(classify(host_sockets(pids)), None)


def reset_namespace_flows(ns: str) -> ResetResult:
    """End the open connections of the app in namespace ns."""
    return _reset(classify(namespace_sockets(ns)), ns)
