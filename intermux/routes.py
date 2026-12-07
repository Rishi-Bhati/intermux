"""Saved routes: what the user routed, kept in their own config file so it survives the window, the helper,
the watcher and reboots.

`$XDG_CONFIG_HOME/intermux/routes.json` (default `~/.config/intermux/routes.json`), mode 0600, written
atomically (temp file in the same directory, fsync, rename). Only the unprivileged bridge of that user
reads and writes it. Root never trusts it: what root needs is passed with each helper request.

The file holds the saved routes, the settings, the last 20 removed routes (for Undo and "Recently removed"),
a ring of the last 10 notices (ids only ever go up), the recent apps, and what each lane looked like the
last time it was seen, so a lane that is down or missing keeps its name.
"""

from __future__ import annotations

import json
import logging
import os
import re
import tempfile
import threading
import time
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

log = logging.getLogger("intermux.routes")

VERSION = 1
MAX_ROUTES = 200
MAX_REMOVED = 20
MAX_NOTICES = 10
MAX_RECENT = 20
RUNNING_CHOICES = ("ask", "close", "adopt", "separate")
DEFAULT_SETTINGS = {"auto_restore": True, "route_on_start": False, "reconnect_on_move": True}
_IFACE_RE = re.compile(r"^[A-Za-z0-9_.:@-]{1,15}$")
KINDS = ("wifi", "ethernet", "usb", "bluetooth", "mobile", "vpn", "virtual", "other")


@dataclass
class Route:
    app: str                           # absolute path
    name: str
    iface: str
    network: Optional[str] = None      # SSID when the lane is Wi-Fi
    dns: str = ""                      # the DNS text the route was made with; "" = automatic
    limit: Optional[Dict[str, Optional[float]]] = None
    restore: bool = True
    running_choice: str = "ask"
    error: Optional[str] = None        # why the last attempt failed
    saved_at: int = 0


@dataclass
class Removed:
    route: Route
    removed_at: int = 0


@dataclass
class Notice:
    id: int
    text: str
    undo: Optional[Dict[str, Any]] = None


@dataclass
class Lane:
    kind: str = "other"
    ssid: Optional[str] = None
    title: str = ""


@dataclass
class Recent:
    app: str
    name: str
    iface: str = ""
    dns: str = ""


@dataclass
class Data:
    routes: List[Route] = field(default_factory=list)
    settings: Dict[str, bool] = field(default_factory=lambda: dict(DEFAULT_SETTINGS))
    removed: List[Removed] = field(default_factory=list)
    notices: List[Notice] = field(default_factory=list)
    last_notice_id: int = 0
    lanes: Dict[str, Lane] = field(default_factory=dict)
    recent: List[Recent] = field(default_factory=list)
    last_root_event: int = 0           # newest watcher event already turned into a notice


def default_path() -> Path:
    base = os.environ.get("XDG_CONFIG_HOME")
    root = Path(base) if base and os.path.isabs(base) else Path(os.path.expanduser("~")) / ".config"
    return root / "intermux" / "routes.json"


# ---------------------------------------------------------------------------
# Reading: every value is checked, the file is the user's and may be edited by hand.
# ---------------------------------------------------------------------------

def _str(value: Any, limit: int = 4096) -> Optional[str]:
    if isinstance(value, str) and value and len(value) <= limit and not any(c in value for c in "\0\r\n"):
        return value
    return None


def _network(value: Any) -> Optional[str]:
    text = _str(value, 128)
    return text if text and text.isprintable() else None


def _int(value: Any, default: int = 0) -> int:
    return value if type(value) is int and value >= 0 else default


def clean_limit(value: Any) -> Optional[Dict[str, Optional[float]]]:
    if not isinstance(value, dict):
        return None
    clean: Dict[str, Optional[float]] = {}
    for key in ("down", "up"):
        item = value.get(key)
        clean[key] = float(item) if isinstance(item, (int, float)) and not isinstance(item, bool) and item > 0 else None
    return clean if clean["down"] or clean["up"] else None


def _route(raw: Any) -> Optional[Route]:
    if not isinstance(raw, dict):
        return None
    app, iface = _str(raw.get("app")), _str(raw.get("iface"), 15)
    if not app or not app.startswith("/") or app.endswith("/") or not iface \
            or not _IFACE_RE.fullmatch(iface) or iface in (".", ".."):
        return None
    choice = raw.get("running_choice")
    return Route(
        app=app,
        name=_str(raw.get("name"), 256) or os.path.basename(app),
        iface=iface,
        network=_network(raw.get("network")),
        dns=raw["dns"] if isinstance(raw.get("dns"), str) and len(raw["dns"]) <= 256 and "\n" not in raw["dns"] else "",
        limit=clean_limit(raw.get("limit")),
        restore=raw["restore"] if isinstance(raw.get("restore"), bool) else True,
        running_choice=choice if choice in RUNNING_CHOICES else "ask",
        error=_str(raw.get("error"), 512),
        saved_at=_int(raw.get("saved_at")),
    )


def data_from_dict(raw: Any) -> Data:
    """Build Data from decoded JSON. Anything malformed is dropped, never raised. Raises ValueError if not a dict."""
    if not isinstance(raw, dict):
        raise ValueError("routes file must be a JSON object")
    data = Data()
    seen = set()
    for item in raw.get("routes") if isinstance(raw.get("routes"), list) else []:
        route = _route(item)
        if route and (route.iface, route.app) not in seen and len(data.routes) < MAX_ROUTES:
            seen.add((route.iface, route.app))
            data.routes.append(route)
    settings = raw.get("settings")
    if isinstance(settings, dict):
        for key in DEFAULT_SETTINGS:
            if isinstance(settings.get(key), bool):
                data.settings[key] = settings[key]
    for item in raw.get("recently_removed") if isinstance(raw.get("recently_removed"), list) else []:
        route = _route(item.get("route") if isinstance(item, dict) else None)
        if route and len(data.removed) < MAX_REMOVED:
            data.removed.append(Removed(route, _int(item.get("removed_at"))))
    last_id = _int(raw.get("last_notice_id"))
    for item in raw.get("notices") if isinstance(raw.get("notices"), list) else []:
        if isinstance(item, dict) and type(item.get("id")) is int and item["id"] > 0 and _str(item.get("text"), 512):
            undo = item.get("undo")
            ok = (isinstance(undo, dict) and isinstance(undo.get("op"), str) and isinstance(undo.get("args"), dict))
            data.notices.append(Notice(item["id"], item["text"], {"op": undo["op"], "args": undo["args"]} if ok else None))
            last_id = max(last_id, item["id"])
    data.notices = data.notices[-MAX_NOTICES:]
    data.last_notice_id = last_id
    lanes = raw.get("lanes")
    for iface, item in (lanes.items() if isinstance(lanes, dict) else []):
        if isinstance(iface, str) and _IFACE_RE.fullmatch(iface) and isinstance(item, dict):
            kind = item.get("kind")
            data.lanes[iface] = Lane(kind if kind in KINDS else "other", _network(item.get("ssid")),
                                     _str(item.get("title"), 128) or iface)
    for item in raw.get("recent") if isinstance(raw.get("recent"), list) else []:
        app = _str(item.get("app")) if isinstance(item, dict) else None
        if app and app.startswith("/") and len(data.recent) < MAX_RECENT:
            data.recent.append(Recent(app, _str(item.get("name"), 256) or os.path.basename(app),
                                      _str(item.get("iface"), 15) or "", _str(item.get("dns"), 256) or ""))
    data.last_root_event = _int(raw.get("last_root_event"))
    return data


def data_to_dict(data: Data) -> Dict[str, Any]:
    return {
        "version": VERSION,
        "routes": [asdict(r) for r in data.routes],
        "settings": dict(data.settings),
        "recently_removed": [{"route": asdict(r.route), "removed_at": r.removed_at} for r in data.removed],
        "notices": [asdict(n) for n in data.notices],
        "last_notice_id": data.last_notice_id,
        "lanes": {iface: asdict(lane) for iface, lane in data.lanes.items()},
        "recent": [asdict(r) for r in data.recent],
        "last_root_event": data.last_root_event,
    }


def write_atomic(path: Path, payload: str) -> None:
    """Write payload to path with mode 0600: temp file in the same directory, fsync, rename, fsync the directory."""
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=str(path.parent), prefix=f".{path.name}.", suffix=".tmp")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            os.fchmod(fh.fileno(), 0o600)
            fh.write(payload)
            fh.flush()
            os.fsync(fh.fileno())
        os.replace(tmp, path)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise
    try:
        dir_fd = os.open(str(path.parent), os.O_RDONLY | os.O_DIRECTORY)
    except OSError:
        return
    try:
        os.fsync(dir_fd)
    except OSError:
        pass
    finally:
        os.close(dir_fd)


def load(path: Path) -> Tuple[Data, bool]:
    """Load the file. Returns (data, existed). A corrupt file is moved to `<name>.bad` and defaults are used."""
    try:
        raw = path.read_bytes()
    except FileNotFoundError:
        return Data(), False
    except OSError as exc:
        log.warning("cannot read %s: %s", path, exc)
        return Data(), True
    try:
        return data_from_dict(json.loads(raw.decode("utf-8"))), True
    except ValueError as exc:
        bad = path.with_name(path.name + ".bad")
        try:
            os.replace(path, bad)
            log.warning("%s is not valid (%s); kept as %s", path, exc, bad)
        except OSError as move_exc:
            log.warning("%s is not valid (%s) and could not be moved aside: %s", path, exc, move_exc)
        return Data(), True


class Store:
    """The routes file with a lock. Every change reloads the file first, so two windows never overwrite each other."""

    def __init__(self, path: Optional[Path] = None, history_path: Optional[Path] = None) -> None:
        self.path = Path(path) if path is not None else default_path()
        self._history_path = history_path
        self._lock = threading.RLock()

    def read(self) -> Data:
        with self._lock:
            data, existed = load(self.path)
            if not existed:
                self._migrate_history(data)
            return data

    def _migrate_history(self, data: Data) -> None:
        """First run: bring the recent apps of the old history file over (read only; the old file stays)."""
        from intermux.ui.history import History
        try:
            items = History(self._history_path).items
        except Exception:  # noqa: BLE001 - an unreadable old file just means no recents
            return
        data.recent = [Recent(i.app, i.name, i.iface, i.dns) for i in items][:MAX_RECENT]

    def edit(self, change) -> Any:
        """Run change(data) on fresh data and save when it did not raise. Returns what change returned."""
        with self._lock:
            data = self.read()
            result = change(data)
            write_atomic(self.path, json.dumps(data_to_dict(data), indent=2, sort_keys=True) + "\n")
            return result


# ---------------------------------------------------------------------------
# Pure changes (each takes Data and mutates it; the Store saves).
# ---------------------------------------------------------------------------

def find(data: Data, iface: str, app: str) -> Optional[Route]:
    return next((r for r in data.routes if r.iface == iface and r.app == app), None)


def save_route(data: Data, route: Route) -> Route:
    """Add or replace the route for (iface, app). A fresh route clears any removed entry of the same pair."""
    route.saved_at = route.saved_at or int(time.time())
    data.routes = [r for r in data.routes if not (r.iface == route.iface and r.app == route.app)]
    data.routes.append(route)
    del data.routes[:-MAX_ROUTES]
    data.removed = [r for r in data.removed if not (r.route.iface == route.iface and r.route.app == route.app)]
    return route


def remove_route(data: Data, iface: str, app: str, now: Optional[int] = None) -> Optional[Route]:
    """Move the saved route to Recently removed (newest first, at most 20). None when there is no such route."""
    route = find(data, iface, app)
    if route is None:
        return None
    data.routes = [r for r in data.routes if r is not route]
    data.removed = ([Removed(route, now if now is not None else int(time.time()))]
                    + [r for r in data.removed if not (r.route.iface == iface and r.route.app == app)])[:MAX_REMOVED]
    return route


def restore_removed(data: Data, iface: str, app: str) -> Optional[Route]:
    """Take the route out of Recently removed and save it again. None when it is not there."""
    entry = next((r for r in data.removed if r.route.iface == iface and r.route.app == app), None)
    if entry is None:
        return None
    data.removed = [r for r in data.removed if r is not entry]
    return save_route(data, entry.route)


def forget_route(data: Data, iface: str, app: str) -> bool:
    """Delete the saved route and its removed entry. True when something was deleted."""
    before = (len(data.routes), len(data.removed))
    data.routes = [r for r in data.routes if not (r.iface == iface and r.app == app)]
    data.removed = [r for r in data.removed if not (r.route.iface == iface and r.route.app == app)]
    return before != (len(data.routes), len(data.removed))


def add_notice(data: Data, text: str, undo: Optional[Dict[str, Any]] = None) -> Notice:
    data.last_notice_id += 1
    notice = Notice(data.last_notice_id, text, undo)
    data.notices = (data.notices + [notice])[-MAX_NOTICES:]
    return notice


def add_recent(data: Data, item: Recent) -> None:
    data.recent = ([item] + [r for r in data.recent if r.app != item.app])[:MAX_RECENT]


def remember_lane(data: Data, iface: str, kind: str, ssid: Optional[str], title: str) -> bool:
    """Record what a lane looks like while it exists. True when that changed the file."""
    lane = Lane(kind if kind in KINDS else "other", ssid, title or iface)
    if data.lanes.get(iface) == lane:
        return False
    data.lanes[iface] = lane
    return True
