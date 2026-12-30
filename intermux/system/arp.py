"""Per-card ARP isolation when two up interfaces share a subnet or router.

Linux answers ARP for any local IP on any interface by default (arp_ignore=0, arp_announce=0).
When two cards sit on the same subnet and InterMux routes an app out of card B, card A can answer
the router's ARP for card B's address with card A's MAC, pulling card B's downloads onto card A.
Raising per-card arp_ignore=1 and arp_announce=2 (never all/ or default/) stops that; effective
values in Linux are max(all, dev), so existing stricter settings are left alone.
"""

from __future__ import annotations

import ipaddress
import logging
import os
import re
import socket
import struct
from pathlib import Path
from typing import Any, Callable, Dict, Iterable, List, Optional, Sequence, Set, Tuple

from intermux import state
from intermux.errors import ValidationError
from intermux.system import netinfo

log = logging.getLogger("intermux.system.arp")

SYSCTL_CONF_DIR = Path("/proc/sys/net/ipv4/conf")
SYS_CLASS_NET = Path("/sys/class/net")
TARGETS: Dict[str, int] = {"arp_ignore": 1, "arp_announce": 2}
_IFACE_RE = re.compile(r"^[A-Za-z0-9_.:@-]{1,15}$")
_FORBIDDEN = frozenset({".", "..", "all", "default", "lo"})
_ETH_P_ARP = 0x0806
_BROADCAST_MAC = b"\xff" * 6
_ZERO_MAC = b"\x00" * 6


def valid_iface(name: Any) -> bool:
    """True for a single-card interface name safe to use under /proc/sys/net/ipv4/conf/."""
    return isinstance(name, str) and bool(_IFACE_RE.fullmatch(name)) and name not in _FORBIDDEN


def routed_devices(st: state.State, extra: Iterable[str] = ()) -> Set[str]:
    """Egress interfaces InterMux is currently routing traffic over (paused and released routes excluded)."""
    devs: Set[str] = set()
    for iface in st.subnets:
        target = st.egress.get(iface)
        if target in ("", state.DEFAULT_EGRESS):
            continue
        dev = target or iface
        if valid_iface(dev):
            devs.add(dev)
    for adoption in st.adoptions:
        if adoption.paused:
            continue
        dev = adoption.egress or adoption.iface
        if valid_iface(dev):
            devs.add(dev)
    for dev in extra:
        if valid_iface(dev):
            devs.add(dev)
    return devs


def _ipv4_networks(interface: netinfo.Interface) -> Set[ipaddress.IPv4Network]:
    nets: Set[ipaddress.IPv4Network] = set()
    for addr in interface.addresses:
        if addr.family != "inet" or not (0 < addr.prefixlen < 32):
            continue
        try:
            ip = ipaddress.IPv4Address(addr.local)
            if ip.is_loopback:
                continue
            nets.add(ipaddress.IPv4Network(f"{addr.local}/{addr.prefixlen}", strict=False))
        except ValueError:
            continue
    return nets


def _ipv4_gateways(interface: netinfo.Interface) -> Set[str]:
    return {gw for gw in interface.gateways if isinstance(gw, str) and gw and ":" not in gw}


def is_bridge(name: str, sys_class_net: Optional[Path] = None) -> bool:
    """True when sysfs marks `name` as a Linux bridge (/sys/class/net/<name>/bridge)."""
    if not valid_iface(name):
        return False
    base = SYS_CLASS_NET if sys_class_net is None else Path(sys_class_net)
    try:
        return (base / name / "bridge").exists()
    except OSError:
        return False


def _eligible(interface: netinfo.Interface, sys_class_net: Optional[Path] = None) -> bool:
    return (
        interface.up
        and valid_iface(interface.name)
        and not interface.is_virtual
        and not is_bridge(interface.name, sys_class_net)
        and "NOARP" not in interface.flags
    )


def shared_subnet_ifaces(routed: Iterable[str], interfaces: Iterable[netinfo.Interface], *,
                         sys_class_net: Optional[Path] = None) -> Set[str]:
    """Up, ARP-capable cards that share an IPv4 subnet or gateway with a routed card (the routed card included).

    Virtual host links (including InterMux's own veth0_* pairs), Linux bridges (/sys/class/net/<name>/bridge),
    and NOARP/tunnel links are excluded. Macvlan uplinks (is_virtual=False) are included like physical cards."""
    eligible: Dict[str, netinfo.Interface] = {}
    nets: Dict[str, Set[ipaddress.IPv4Network]] = {}
    gws: Dict[str, Set[str]] = {}
    for iface in interfaces:
        if not _eligible(iface, sys_class_net):
            continue
        iface_nets = _ipv4_networks(iface)
        iface_gws = _ipv4_gateways(iface)
        if not iface_nets and not iface_gws:
            continue
        eligible[iface.name] = iface
        nets[iface.name] = iface_nets
        gws[iface.name] = iface_gws

    def share_router(a: str, b: str) -> bool:
        if gws[a] & gws[b]:
            return True
        return any(na.overlaps(nb) for na in nets[a] for nb in nets[b])

    needed: Set[str] = set()
    for dev in set(routed):
        if dev not in eligible:
            continue
        peers = {other for other in eligible if other != dev and share_router(dev, other)}
        if peers:
            needed.add(dev)
            needed.update(peers)
    return needed


def _knob_path(iface: str, knob: str, conf_dir: Optional[Path] = None) -> Path:
    if not valid_iface(iface) or knob not in TARGETS:
        raise ValidationError(f"unsafe arp sysctl target: {iface!r}/{knob!r}")
    return Path(SYSCTL_CONF_DIR if conf_dir is None else conf_dir) / iface / knob


def _read_conf_int(path: Path, iface: str, knob: str, *, log_missing: bool = False) -> Optional[int]:
    try:
        text = path.read_text(encoding="utf-8").strip()
    except FileNotFoundError as exc:
        if log_missing:
            log.warning("cannot read %s on %s: %s", knob, iface, exc)
        return None
    except OSError as exc:
        log.warning("cannot read %s on %s: %s", knob, iface, exc)
        return None
    return int(text) if text.isdigit() else None


def read_knob(iface: str, knob: str, conf_dir: Optional[Path] = None, *,
              log_missing: bool = False) -> Optional[int]:
    """Read an integer per-card ARP sysctl, or None when unavailable."""
    path = _knob_path(iface, knob, conf_dir)
    return _read_conf_int(path, iface, knob, log_missing=log_missing)


def _read_all_knob(knob: str, conf_dir: Path) -> int:
    val = _read_conf_int(conf_dir / "all" / knob, "all", knob, log_missing=False)
    return 0 if val is None else val


def _proxy_arp_on(iface: str, conf_dir: Path) -> bool:
    val = _read_conf_int(conf_dir / iface / "proxy_arp", iface, "proxy_arp", log_missing=False)
    return bool(val and val > 0)


def write_knob(iface: str, knob: str, value: int, conf_dir: Optional[Path] = None) -> bool:
    """Write an integer per-card ARP sysctl and verify it took effect; logs one plain line on failure."""
    path = _knob_path(iface, knob, conf_dir)
    want = str(value)
    try:
        path.write_text(want, encoding="utf-8")
        if path.read_text(encoding="utf-8").strip() == want:
            return True
        log.warning("cannot set %s=%s on %s: kernel kept a different value", knob, want, iface)
        return False
    except OSError as exc:
        log.warning("cannot set %s=%s on %s: %s", knob, want, iface, exc)
        return False


def build_garp_frames(mac: Optional[str], ip: str) -> List[bytes]:
    """Build one gratuitous ARP request (RFC 5227) and one gratuitous ARP reply Ethernet frame. Pure."""
    if not isinstance(mac, str):
        return []
    parts = mac.split(":")
    if len(parts) != 6:
        return []
    try:
        mac_bytes = bytes(int(p, 16) for p in parts)
        addr = ipaddress.IPv4Address(ip)
    except ValueError:
        return []
    if mac_bytes in (_ZERO_MAC, _BROADCAST_MAC) or addr.is_loopback or addr.is_unspecified:
        return []
    ip_bytes = addr.packed
    eth = _BROADCAST_MAC + mac_bytes + struct.pack("!H", _ETH_P_ARP)
    req = struct.pack("!HHBBH6s4s6s4s", 1, 0x0800, 6, 4, 1, mac_bytes, ip_bytes, _ZERO_MAC, ip_bytes)
    rep = struct.pack("!HHBBH6s4s6s4s", 1, 0x0800, 6, 4, 2, mac_bytes, ip_bytes, _BROADCAST_MAC, ip_bytes)
    return [eth + req, eth + rep]


def announce_interface(interface: netinfo.Interface) -> bool:
    """Send gratuitous ARP frames for interface's IPv4 addresses so neighbours drop stale MAC entries."""
    if not valid_iface(interface.name) or not interface.mac:
        return False
    frames: List[bytes] = []
    seen_ips: Set[str] = set()
    for addr in interface.addresses:
        if addr.family != "inet" or addr.local in seen_ips:
            continue
        seen_ips.add(addr.local)
        frames.extend(build_garp_frames(interface.mac, addr.local))
    if not frames:
        return False
    af_packet = getattr(socket, "AF_PACKET", None)
    if af_packet is None:
        return False
    try:
        with socket.socket(af_packet, socket.SOCK_RAW, socket.htons(_ETH_P_ARP)) as sock:
            sock.bind((interface.name, 0))
            for frame in frames:
                sock.send(frame)
        return True
    except OSError as exc:
        log.warning("cannot send gratuitous ARP on %s: %s", interface.name, exc)
        return False


def sync(arp_prev: Dict[str, Dict[str, str]], wanted: Set[str], interfaces: Sequence[netinfo.Interface], *,
         conf_dir: Optional[Path] = None,
         before_write: Optional[Callable[[], None]] = None,
         announcer: Optional[Callable[[netinfo.Interface], bool]] = None) -> bool:
    """Apply per-card ARP isolation to `wanted` cards and restore any previously modified card no longer wanted.

    Mutates `arp_prev` in place and returns True if `arp_prev` changed. Calls `before_write` after recording
    new original values and before writing sysctls so a crash leaves the original values on disk. Never
    overwrites a value that something else changed meanwhile."""
    changed = False
    base_dir = SYSCTL_CONF_DIR if conf_dir is None else conf_dir
    announce = announce_interface if announcer is None else announcer
    by_name = {i.name: i for i in interfaces}
    to_write: List[Tuple[str, str, int, bool]] = []
    need_persist = False

    all_vals = {knob: _read_all_knob(knob, base_dir) for knob in TARGETS}
    all_proxy_arp = _read_all_knob("proxy_arp", base_dir) > 0
    if wanted and all_proxy_arp:
        log.info("leaving ARP settings alone: proxy_arp is on in ipv4/conf/all")
    else:
        for iface in sorted(wanted):
            if not valid_iface(iface):
                continue
            if _proxy_arp_on(iface, base_dir):
                log.info("leaving ARP settings alone on %s: proxy_arp is on", iface)
                continue
            saved = arp_prev.get(iface, {})
            for knob, target in TARGETS.items():
                cur = read_knob(iface, knob, base_dir, log_missing=True)
                if cur is None or max(cur, all_vals[knob]) >= target:
                    continue
                if not os.access(_knob_path(iface, knob, base_dir), os.W_OK):
                    log.warning("cannot set %s=%d on %s: permission denied", knob, target, iface)
                    continue
                newly_recorded = knob not in saved
                if newly_recorded:
                    arp_prev.setdefault(iface, {})[knob] = str(cur)
                    saved = arp_prev[iface]
                    changed = True
                    need_persist = True
                to_write.append((iface, knob, target, newly_recorded))

    if need_persist and before_write is not None:
        before_write()

    newly_applied: Set[str] = set()
    for iface, knob, target, newly_recorded in to_write:
        if write_knob(iface, knob, target, base_dir):
            newly_applied.add(iface)
        elif newly_recorded:
            entry = arp_prev.get(iface)
            if entry is not None:
                entry.pop(knob, None)
                if not entry:
                    arp_prev.pop(iface, None)

    for iface in sorted(newly_applied):
        interface = by_name.get(iface)
        if interface is not None:
            announce(interface)

    for iface in sorted(list(arp_prev)):
        if iface in wanted:
            continue
        if not valid_iface(iface):
            arp_prev.pop(iface, None)
            changed = True
            continue
        saved = arp_prev[iface]
        remaining: Dict[str, str] = {}
        for knob, prev_str in saved.items():
            if knob not in TARGETS or not prev_str.isdigit():
                continue
            knob_path = _knob_path(iface, knob, base_dir)
            cur = read_knob(iface, knob, base_dir, log_missing=False)
            if cur is None:
                if knob_path.exists():
                    remaining[knob] = prev_str
                continue
            if cur != TARGETS[knob]:
                log.info("leaving %s=%d on %s (changed outside InterMux)", knob, cur, iface)
                continue
            if not write_knob(iface, knob, int(prev_str), base_dir) and knob_path.exists():
                remaining[knob] = prev_str
        if remaining:
            if remaining != saved:
                arp_prev[iface] = remaining
                changed = True
        else:
            arp_prev.pop(iface, None)
            changed = True

    return changed
