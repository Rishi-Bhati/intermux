"""The Wi-Fi network (SSID) each wireless interface is connected to.

Used to tell a lane apart from its network: the same Wi-Fi name coming back, possibly on another adapter name.
Reads `iw dev` first (one call lists every interface) and falls back to NetworkManager (`nmcli`). Every
answer is a plain dict {interface: ssid}; an interface with no connection or an unknown one is left out.
"""

from __future__ import annotations

import json
import logging
import os
from typing import Dict, Optional

from intermux.system import commands

log = logging.getLogger("intermux.wifi")

# Test hook: a root-owned JSON object {"wlan0": "mist"} that replaces the lookups (used by the Docker
# end-to-end test, where no radio exists). The directory is root-only (0700).
FAKE_FILE = "/run/intermux/ssids.json"
_MAX_SSID = 128


def clean_ssid(value: Optional[str]) -> Optional[str]:
    """An SSID as stored: stripped, not empty, printable and not absurdly long; otherwise None."""
    if not isinstance(value, str):
        return None
    value = value.strip()
    if not value or len(value) > _MAX_SSID or not value.isprintable():
        return None
    return value


def parse_iw_dev(text: str) -> Dict[str, str]:
    """`iw dev` output -> {interface: ssid} for the interfaces that report an ssid. Pure."""
    found: Dict[str, str] = {}
    current: Optional[str] = None
    for line in text.splitlines():
        line = line.strip()
        if line.startswith("Interface "):
            current = line.split(None, 1)[1].strip()
        elif line.startswith("ssid ") and current:
            ssid = clean_ssid(line[len("ssid "):])
            if ssid:
                found[current] = ssid
    return found


def parse_nmcli_devices(text: str) -> Dict[str, str]:
    """`nmcli -t -f DEVICE,TYPE,STATE,CONNECTION device` -> {wifi interface: connection name}. Pure.

    The connection name is the SSID unless the user renamed the profile; it is the best NetworkManager gives
    without a scan."""
    found: Dict[str, str] = {}
    for line in text.splitlines():
        parts = _split_terse(line)
        if len(parts) < 4 or parts[1] != "wifi" or not parts[2].startswith("connected"):
            continue
        ssid = clean_ssid(parts[3])
        if ssid:
            found[parts[0]] = ssid
    return found


def _split_terse(line: str) -> list:
    fields, current, escaped = [], [], False
    for ch in line:
        if escaped:
            current.append(ch)
            escaped = False
        elif ch == "\\":
            escaped = True
        elif ch == ":":
            fields.append("".join(current))
            current = []
        else:
            current.append(ch)
    fields.append("".join(current))
    return fields


def _fake() -> Optional[Dict[str, str]]:
    try:
        with open(FAKE_FILE, encoding="utf-8") as fh:
            data = json.load(fh)
    except (OSError, ValueError):
        return None
    if not isinstance(data, dict):
        return None
    return {k: v for k, v in ((k, clean_ssid(v)) for k, v in data.items()) if v and isinstance(k, str)}


def ssids() -> Dict[str, str]:
    """The SSID of every connected wireless interface; {} when nothing can be read."""
    fake = _fake()
    if fake is not None and os.geteuid() == 0:
        return fake
    iw = commands.which("iw")
    if iw:
        result = commands.run([iw, "dev"], timeout=3)
        if result.ok:
            found = parse_iw_dev(result.stdout)
            if found:
                return found
    nmcli = commands.which("nmcli")
    if nmcli:
        result = commands.run([nmcli, "-t", "-f", "DEVICE,TYPE,STATE,CONNECTION", "device"], timeout=3)
        if result.ok:
            return parse_nmcli_devices(result.stdout)
    return {}
