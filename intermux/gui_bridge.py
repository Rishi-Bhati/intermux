"""Unprivileged NDJSON service for the native desktop UI."""

from __future__ import annotations

import calendar
import json
import logging
import os
import queue
import re
import sys
import threading
import time
from collections import Counter
from dataclasses import asdict
from pathlib import Path
from types import SimpleNamespace
from typing import Any, BinaryIO, Callable, Dict, Iterable, List, Optional, Set, Tuple

from intermux import apps, bugreport, daemon_client, dnsconf, engine, report, restore, routes, state
from intermux.apps import desktop_entries
from intermux.errors import InterMuxError, NotFoundError, ValidationError
from intermux.helper import client as helper_client
from intermux.helper import protocol as helper_protocol
from intermux.system import adopt, commands, deps, netinfo, netns, nm, passwordless, procs, session, traffic, wifi
from intermux.ui.icons import resolve_desktop_icon_path
from intermux.ui.monitor import visible_lanes

log = logging.getLogger(__name__)
VERSION = 1
MAX_LINE = 512 * 1024
# The native window waits 120 s for queued route changes after it closes; finish them a little sooner.
ACTION_DRAIN_SECONDS = 110.0
DAEMON_TOPICS = ["interfaces", "bindings", "gui"]
HELPER_OPS = {
    "stop_app", "restart_app", "move_app", "kill_app", "release_adoption",
    "verify", "set_dns", "set_limit", "remove_namespace", "reconnect", "teardown_idle", "reset",
}
ROUTE_OPS = {"remove_route", "restore_route", "forget_route", "start_app", "set_settings",
             "set_route_options", "restore_now"}
# What the bridge, not the window, supplies to the helper: the window may not choose them.
BRIDGE_ONLY = ("env", "network", "auto_restore", "reconnect_on_move")
EMPTY_OPS = {"apps", "vpn_list", "save_report", "open_report"}
READ_OPS = {"apps", "resolve_app", "running_apps", "vpn_list"}
UUID = re.compile(r"[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}")


def _fields(args: dict, *required: str) -> None:
    missing = set(required) - args.keys()
    extra = args.keys() - set(required)
    if missing:
        raise ValidationError("missing argument: " + min(missing))
    if extra:
        raise ValidationError("unknown argument: " + min(extra))


def _text(value: Any, name: str) -> str:
    if isinstance(value, str) and value and not any(char in value for char in "\0\r\n"):
        try:
            if len(value.encode("utf-8")) <= 4096:
                return value
        except UnicodeEncodeError:
            pass
    raise ValidationError(f"{name} must be a non-empty string of up to 4096 UTF-8 bytes without control characters")


def _helper_args(op: str, args: dict) -> dict:
    if "env" in args:
        raise ValidationError("the bridge supplies the desktop environment")
    for key in BRIDGE_ONLY[1:]:
        if key in args:
            raise ValidationError(f"the bridge supplies {key}")
    if op == "move_app" and "restore" in args:
        raise ValidationError("the bridge supplies restore")
    dns = args.get("dns")
    if op in ("bind", "set_dns") and isinstance(dns, str) and dns not in (dnsconf.AUTO, dnsconf.KEEP):
        try:
            args = dict(args, dns=dnsconf.parse_servers(dns))
        except ValueError as exc:
            raise ValidationError(str(exc)) from None
    return helper_protocol.validate_request({
        "v": helper_protocol.PROTOCOL_VERSION, "action": op, "params": args,
    })[1]


def _validate_args(op: str, args: dict) -> dict:
    if op in HELPER_OPS:
        checked = _helper_args(op, args)
        if op == "move_app" and "running_policy" not in args:
            checked["implicit_policy"] = True
        return checked
    if op in EMPTY_OPS:
        _fields(args)
    elif op == "snapshot":
        if args and (args.keys() != {"force"} or not isinstance(args["force"], bool)):
            raise ValidationError("snapshot accepts only a boolean force argument")
    elif op == "batch":
        _fields(args, "ops")
        ops = args["ops"]
        if not isinstance(ops, list) or not 1 <= len(ops) <= helper_protocol.MAX_BATCH_OPS:
            raise ValidationError(f"ops must be a list of 1 to {helper_protocol.MAX_BATCH_OPS} operations")
        clean = []
        for item in ops:
            if not isinstance(item, dict) or item.get("op") not in ("bind", "adopt"):
                raise ValidationError("each batch operation must be bind or adopt")
            kind = item["op"]
            fields = {key: value for key, value in item.items() if key != "op"}
            checked = dict(_helper_args(kind, fields), op=kind)
            if kind == "bind" and "running_policy" not in fields:
                checked["implicit_policy"] = True       # the route's remembered choice may apply
            if "restore" not in fields:
                checked["implicit_restore"] = True      # the saved route's own flag may apply
            clean.append(checked)
        return {"ops": clean}
    elif op == "bind":
        return _validate_args("batch", {"ops": [dict(args, op="bind")]})
    elif op in ("remove_route", "restore_route", "forget_route", "start_app"):
        _fields(args, "iface", "app")
        _helper_args("remove_route", args)
    elif op == "restore_now":
        _fields(args, "iface")
        _helper_args("restore_now", args)
    elif op == "set_settings":
        extra = args.keys() - {"auto_restore", "route_on_start", "reconnect_on_move"}
        if extra:
            raise ValidationError("unknown argument: " + min(extra))
        if not all(isinstance(value, bool) for value in args.values()):
            raise ValidationError("settings must be booleans")
    elif op == "set_route_options":
        extra = args.keys() - {"iface", "app", "restore", "running_choice", "network"}
        if extra:
            raise ValidationError("unknown argument: " + min(extra))
        for key in ("iface", "app"):
            if key not in args:
                raise ValidationError("missing argument: " + key)
        _helper_args("remove_route", {key: args[key] for key in ("iface", "app")})
        if "restore" in args and not isinstance(args["restore"], bool):
            raise ValidationError("restore must be a boolean")
        if "running_choice" in args and args["running_choice"] not in routes.RUNNING_CHOICES:
            raise ValidationError("running_choice must be one of " + ", ".join(routes.RUNNING_CHOICES))
        if "network" in args and args["network"] is not None and not state.valid_network_name(args["network"]):
            raise ValidationError("network must be null or a name of 1 to 128 printable characters")
    elif op in ("resolve_app", "vpn_import", "open_report_folder"):
        _fields(args, "path")
        path = _text(args["path"], "path")
        if op != "resolve_app" and not os.path.isabs(path):
            raise ValidationError("path must be absolute")
    elif op == "running_apps":
        _fields(args, "paths")
        paths = args["paths"]
        if not isinstance(paths, list) or len(paths) > helper_protocol.MAX_BATCH_OPS:
            raise ValidationError(f"paths must be a list of up to {helper_protocol.MAX_BATCH_OPS} paths")
        for path in paths:
            _helper_args("kill_app", {"app": path})
    elif op == "open_log":
        return _helper_args("stop_app", args)
    elif op == "passwordless":
        _fields(args, "on")
        if not isinstance(args["on"], bool):
            raise ValidationError("on must be a boolean")
    elif op in ("vpn_connect", "vpn_disconnect"):
        _fields(args, "uuid", "apps_only") if op == "vpn_connect" else _fields(args, "uuid")
        if not UUID.fullmatch(_text(args["uuid"], "uuid")):
            raise ValidationError("invalid VPN UUID")
        if op == "vpn_connect" and not isinstance(args["apps_only"], bool):
            raise ValidationError("apps_only must be a boolean")
    else:
        raise ValidationError("unknown operation")
    return args


def _parse_request(obj: Any) -> tuple[int, str, dict]:
    if not isinstance(obj, dict):
        raise ValidationError("request must be an object")
    _fields(obj, "v", "id", "op", "args")
    if type(obj["v"]) is not int or obj["v"] != VERSION:
        raise ValidationError(f"unsupported protocol version; expected {VERSION}")
    if type(obj["id"]) is not int:
        raise ValidationError("id must be an integer")
    if not isinstance(obj["op"], str) or not isinstance(obj["args"], dict):
        raise ValidationError("op must be a string and args must be an object")
    return obj["id"], obj["op"], _validate_args(obj["op"], obj["args"])


def _env() -> dict:
    return session.build_app_env(session.detect_session(probe=True))


def _app_entry(entry: desktop_entries.AppEntry, recent: bool) -> dict:
    icon = resolve_desktop_icon_path(entry.icon)
    return {
        "name": entry.name,
        "path": entry.binary or entry.desktop_file,
        "description": entry.comment,
        "icon": str(icon) if icon else None,
        "bindable": entry.bindable,
        "reason": entry.reason,
        "recent": recent,
    }


def _custom_entry(path: str, name: str = "", recent: bool = False) -> dict:
    reason = ""
    try:
        path = apps.resolve_app_path(path)
        _helper_args("kill_app", {"app": path})
    except (NotFoundError, ValidationError) as exc:
        reason = exc.message
    return {
        "name": name or os.path.basename(path),
        "path": path,
        "description": "",
        "icon": None,
        "bindable": not reason,
        "reason": reason,
        "recent": recent,
    }


_STORE: list = []


def store() -> routes.Store:
    """The user's routes file (one Store per process; tests replace it with `use_store`)."""
    if not _STORE:
        _STORE.append(routes.Store())
    return _STORE[0]


def use_store(new: routes.Store | None) -> None:
    _STORE.clear()
    if new is not None:
        _STORE.append(new)


def _installed_apps() -> list:
    entries = desktop_entries.scan_desktop_entries()
    recent = store().read().recent
    recent_paths = {item.app: item for item in recent}
    installed = [_app_entry(entry, entry.binary in recent_paths) for entry in entries]
    installed_paths = {entry["path"] for entry in installed}
    installed.extend(_custom_entry(item.app, item.name, recent=True)
                     for item in recent if item.app not in installed_paths)
    for entry in installed:
        previous = recent_paths.get(entry["path"])
        if previous:
            entry.update(recent_iface=previous.iface, recent_dns=previous.dns)
    order = {item.app: index for index, item in enumerate(recent)}
    return sorted(installed, key=lambda entry: order.get(entry["path"], len(order)))


def _resolve_app(path: str) -> dict:
    entries = desktop_entries.scan_desktop_entries()
    recent = store().read().recent

    def known(app: str):
        return next((item for item in recent if item.app == app), None)

    for entry in entries:
        if path in (entry.desktop_file, entry.binary):
            return _app_entry(entry, known(entry.binary or path) is not None)
    resolved = _custom_entry(path)
    for entry in entries:
        if resolved["path"] == entry.binary:
            return _app_entry(entry, known(entry.binary) is not None)
    previous = known(resolved["path"])
    if previous:
        resolved.update(name=previous.name, recent=True)
    return resolved


def _bindings(st: state.State, uid: int) -> list:
    table = procs.list_procs()
    processes = {proc.pid: proc for proc in table if proc.uid == uid}
    by_namespace: dict[int, list[procs.Proc]] = {}
    for proc in processes.values():
        if proc.netns is not None:
            by_namespace.setdefault(proc.netns, []).append(proc)

    namespace_bindings = Counter(binding.namespace for binding in st.bindings)
    bindings = []
    for binding in st.bindings:
        if binding.uid is not None and binding.uid != uid:
            continue
        if binding.released:
            continue        # taken off its route: it keeps running on the default network and is not a route
        inode = procs.netns_inode(binding.namespace)
        launch = processes.get(binding.pid)
        if binding.uid is None and (launch is None or inode is None or launch.netns != inode):
            continue
        members = by_namespace.get(inode, [])
        if members and namespace_bindings[binding.namespace] > 1:
            comm = apps.get_handler(binding.app).comm_names(binding.app)
            matching = {proc.pid for proc in procs.find_app_procs(binding.app, comm, uid, processes=members)}
            if binding.pid:
                descendants = set(procs.descendants([binding.pid], list(processes.values()), uid))
                matching.update(proc.pid for proc in members if proc.pid in descendants)
            pids = sorted(matching)
        else:
            pids = sorted(proc.pid for proc in members)
        bindings.append({
            # an app moved without a restart is shown on the lane it was moved to
            "iface": binding.lane, "app": binding.app, "name": binding.app_name,
            "kind": "bound", "id": None, "running": bool(pids), "pids": pids,
            "log_path": binding.log_path or None, "restore": binding.restore, "network": binding.network,
            "paused": st.egress.get(binding.iface) == "",
            "live_move": bool(pids) and engine.live_move_possible(st, binding, table),
        })
    for shifted in st.adoptions:
        if shifted.uid != uid:
            continue
        members = adopt.read_group_pids(shifted.group)
        pids = sorted(set(members or shifted.pids).intersection(processes))
        bindings.append({
            "iface": shifted.iface, "app": shifted.app, "name": shifted.app_name,
            "kind": "shifted", "id": shifted.id, "running": bool(pids), "pids": pids, "log_path": None,
            "restore": shifted.restore, "network": shifted.network, "paused": shifted.paused,
            "live_move": bool(pids),
        })
    return bindings


# ---------------------------------------------------------------------------
# Snapshot composition (pure)
# ---------------------------------------------------------------------------

def lane_names(interfaces: Dict[str, Any], remembered: Iterable[str], lanes: Dict[str, routes.Lane]) -> List[str]:
    """Names of the lanes to show, in a stable order. A remembered lane whose adapter is gone keeps its place:
    it is sorted as if it were up, by the kind it had when it was last seen."""
    remembered = list(dict.fromkeys(remembered))
    shown = visible_lanes(interfaces.values(), remembered)
    ghosts = [SimpleNamespace(name=name, kind=lanes[name].kind if name in lanes else "other", up=True,
                              bindable=True, is_virtual=False)
              for name in remembered if name not in interfaces]
    ordered = [lane.name for lane in visible_lanes([*shown, *ghosts], remembered)]
    return ordered + [name for name in remembered if name not in ordered]


def route_status(*, running: bool, available: bool, paused: bool, starting: bool, error: Optional[str]) -> str:
    """The status word of one route row (spec 3.1)."""
    if starting:
        return "starting"
    if not running:
        return "failed" if error else "not_running"
    return "waiting" if paused or not available else "routed"


def merge_bindings(live: List[dict], data: routes.Data, available: Callable[[str, Optional[str]], bool],
                   starting: Set[Tuple[str, str]]) -> List[dict]:
    """Rows for the window: every live route with its saved options, then every saved route that is not live
    (its app is not running) as `not_running`. `available(iface, network)` says whether the route's network
    is up right now."""
    rows: List[dict] = []
    seen = set()
    for live_row in live:
        row = {key: value for key, value in live_row.items() if key not in ("restore", "network", "paused")}
        saved = routes.find(data, row["iface"], row["app"])
        key = (row["iface"], row["app"])
        seen.add(key)
        network = saved.network if saved else live_row.get("network")
        row.update(
            status=route_status(running=row["running"], available=available(row["iface"], network),
                                paused=bool(live_row.get("paused")), starting=key in starting,
                                error=saved.error if saved else None),
            restore=saved.restore if saved else live_row.get("restore", True),
            network=network,
            running_choice=saved.running_choice if saved else "ask",
            error=None if row["running"] or not saved else saved.error,
            saved=saved is not None,
        )
        rows.append(row)
    for saved in data.routes:
        key = (saved.iface, saved.app)
        if key in seen:
            continue
        rows.append({
            "iface": saved.iface, "app": saved.app, "name": saved.name, "kind": "bound", "id": None,
            "running": False, "pids": [], "log_path": None,
            "live_move": False,
            "status": route_status(running=False, available=available(saved.iface, saved.network), paused=False,
                                   starting=key in starting, error=saved.error),
            "restore": saved.restore, "network": saved.network, "running_choice": saved.running_choice,
            "error": saved.error, "saved": True,
        })
    return rows


def notice_for(event: Any, title: str, name: str) -> Tuple[str, Optional[dict]]:
    """Text (and Undo, when there is one) of the notice for a watcher event. Pure."""
    if event.kind == "restored":
        return f"{title} is back. {name} is routed through it again.", None
    if event.kind == "paused":
        return f"{title} is gone. {name} paused until it returns.", None
    return (f"{title} is gone. {name} now uses the default network.",
            {"op": "restore_route", "args": {"iface": event.iface, "app": event.app}})


def _event_time(event: Any) -> Optional[float]:
    """When the watcher noted an event (UTC seconds), or None when the time cannot be read."""
    try:
        return float(calendar.timegm(time.strptime(str(event.at)[:19], "%Y-%m-%dT%H:%M:%S")))
    except ValueError:
        return None


def apply_root_events(data: routes.Data, events: Iterable[Any], uid: int) -> bool:
    """Turn new watcher events of this user into notices, and move routes that the watcher removed to Recently
    removed. Events older than the saved route they name belong to an earlier route and are skipped, and a
    fresh file does not announce history. Returns True when `data` changed."""
    mine = sorted((e for e in events if e.uid == uid and e.id > data.last_root_event), key=lambda e: e.id)
    if not mine:
        return False
    fresh = data.last_root_event == 0
    for event in mine[-routes.MAX_NOTICES:]:
        route = routes.find(data, event.iface, event.app)
        when = _event_time(event)
        if route is not None and when is not None and when + 2 < route.saved_at:
            continue
        if fresh and route is None:
            continue
        lane = data.lanes.get(event.iface)
        title = event.network or (lane.ssid or lane.title if lane else None) or event.iface
        if event.kind == "removed":
            routes.remove_route(data, event.iface, event.app)
        text, undo = notice_for(event, title, event.name or (route.name if route else os.path.basename(event.app)))
        routes.add_notice(data, text, undo)
    data.last_root_event = mine[-1].id
    return True


class _Service:
    def __init__(self, emit: Callable[[dict], None], closed: threading.Event) -> None:
        self._emit = emit
        self._closed = closed
        self._daemon: daemon_client.DaemonClient | None = None
        self._daemon_lock = threading.Lock()
        self._daemon_ready = threading.Event()
        self._rates = traffic.RateTracker()
        self._reports: dict[str, Path] = {}
        self._snapshot_dirty = threading.Event()
        self._snapshot_at = float("-inf")
        self._topology: tuple[dict, state.State, list] = ({}, state.State(), [])
        self._environment: dict = {}
        self._ssids: Dict[str, str] = {}
        self._starting: Set[Tuple[str, str]] = set()
        self._starting_lock = threading.Lock()

    def _event(self, name: str, data: dict) -> None:
        if name == "gui.raise":
            self._emit({"v": VERSION, "event": name, "data": data})
            return
        if name == "client.reconnected":
            self._daemon_ready.set()
        elif name == "client.disconnected":
            self._daemon_ready.clear()
        if (name.startswith(("interface.", "route.", "binding.", "adoption."))
                or name in ("app.exited", "client.reconnected", "client.disconnected")):
            self._snapshot_dirty.set()
            self._emit({"v": VERSION, "event": "refresh", "data": {}})

    def connect_daemon(self) -> None:
        path = daemon_client.socket_path()
        if path is None or self._closed.is_set():
            return
        client = daemon_client.DaemonClient("gui", self._event, path=path)
        try:
            if daemon_client.ensure_daemon() and not self._closed.is_set():
                client.connect()
                client.subscribe(DAEMON_TOPICS)
                self._event("client.reconnected", {})
        except (OSError, daemon_client.DaemonError):
            log.debug("Initial GUI daemon connection failed", exc_info=True)
            client.close()
            client = daemon_client.DaemonClient("gui", self._event, path=path)
        with self._daemon_lock:
            if not self._closed.is_set():
                self._daemon = client
                client.start_reconnecting(DAEMON_TOPICS)
                return
        client.close()

    def close(self) -> None:
        with self._daemon_lock:
            client = self._daemon
        if client is not None:
            client.close()

    def snapshot(self, force: bool = False) -> dict:
        now = time.monotonic()
        uid = os.getuid()
        if force or self._snapshot_dirty.is_set() or now - self._snapshot_at >= 4:
            self._snapshot_dirty.clear()
            interfaces = {interface.name: interface for interface in netinfo.list_interfaces()}
            st = state.load_state()
            bindings = _bindings(st, uid)
            try:
                self._ssids = wifi.ssids()
            except Exception:  # noqa: BLE001 - a missing name must never break the snapshot
                log.debug("cannot read Wi-Fi names", exc_info=True)
                self._ssids = {}
            self._topology = interfaces, st, bindings
            self._environment = {
                "passwordless": bool(passwordless.status().get("enabled")),
                "dependencies": [dependency.tool for dependency in deps.missing_required()],
                "vpn_available": nm.available(),
            }
            self._snapshot_at = now
        interfaces, st, live = self._topology
        data = self._reconcile(st, interfaces, uid)
        saved_ifaces = [route.iface for route in data.routes]
        remembered = dict.fromkeys([*st.subnets, *(row["iface"] for row in live), *saved_ifaces])
        names = lane_names(interfaces, remembered, data.lanes)
        veths = {iface: netns.veth_names(iface)[0] for iface in st.subnets}
        counters = traffic.read_counters([*names, *veths.values()])
        samples = {name: traffic.iface_sample(counters[name]) for name in names if name in counters}
        samples.update({f"namespace/{iface}": traffic.veth_sample(counters[veth])
                        for iface, veth in veths.items() if veth in counters})
        self._rates.update(samples, time.monotonic())

        def rate(name: str) -> dict | None:
            if name not in samples:
                return None
            down, up = self._rates.rate(name)
            return {"down": down, "up": up}

        def available(iface: str, network: Optional[str]) -> bool:
            info = interfaces.get(iface)
            return bool(info is not None and info.up and info.bindable
                        and restore.same_network(network, self._ssids.get(iface)))

        with self._starting_lock:
            starting = set(self._starting)
        bindings = merge_bindings(live, data, available, starting)
        waiting_lanes = {row["iface"] for row in bindings if row["saved"] and not available(row["iface"], row["network"])}
        rows = []
        for iface in names:
            info = interfaces.get(iface)
            remembered_lane = data.lanes.get(iface)
            gateways = info.gateways if info else []
            limit = st.limits.get(iface)
            kind = info.kind if info else (remembered_lane.kind if remembered_lane else "other")
            ssid = self._ssids.get(iface) if info and info.up else (remembered_lane.ssid if remembered_lane else None)
            has_namespace = iface in st.subnets
            rows.append({
                "name": iface,
                "kind": kind,
                "state": ("up" if info.up else "down") if info else "missing",
                "bindable": info.bindable if info else False,
                "ipv4": info.ipv4_cidrs if info else [],
                "gateway": gateways[0] if gateways else None,
                "dns": list(st.dns.get(iface, [])),
                "limit": {key: limit.get(key) for key in ("down", "up")} if limit else None,
                "rates": rate(iface),
                "namespace_rates": rate(f"namespace/{iface}"),
                "has_namespace": has_namespace,
                "ssid": ssid,
                "title": ssid or (remembered_lane.title if remembered_lane and not info else None) or iface,
                "waiting": iface in waiting_lanes,
                "can_set_dns": has_namespace,
                "can_set_limit": has_namespace,
                "can_check_ip": has_namespace and st.egress.get(iface) != "",
            })
        return {
            "interfaces": rows,
            "bindings": bindings,
            "settings": dict(data.settings),
            "recently_removed": [{"app": item.route.app, "name": item.route.name, "iface": item.route.iface,
                                  "network": item.route.network, "removed_at": item.removed_at}
                                 for item in data.removed],
            "notices": [{"id": n.id, "text": n.text, "undo": n.undo} for n in data.notices],
            "daemon_connected": bool(self._daemon_ready.is_set() and self._daemon and self._daemon.is_connected),
            **self._environment,
        }

    def _reconcile(self, st: state.State, interfaces: dict, uid: int) -> routes.Data:
        """The user's routes file, brought up to date with what the watcher did and with what the lanes look
        like now (so a lane that goes missing keeps its name). Written only when something changed."""
        def change(data: routes.Data) -> bool:
            changed = apply_root_events(data, st.events, uid)
            for route in data.routes:
                info = interfaces.get(route.iface)
                if info is not None and info.up:
                    ssid = self._ssids.get(route.iface) if info.kind == "wifi" else None
                    changed |= routes.remember_lane(data, route.iface, info.kind, ssid, ssid or route.iface)
            return changed

        data = store().read()
        probe = routes.data_to_dict(data)
        if change(data) or routes.data_to_dict(data) != probe:
            try:
                store().edit(change)
            except OSError:
                log.warning("cannot save %s", store().path, exc_info=True)
            data = store().read()
        return data

    # -- routes ------------------------------------------------------------------------------------

    def _fresh_ssids(self) -> Dict[str, str]:
        try:
            return wifi.ssids()
        except Exception:  # noqa: BLE001
            return {}

    def _prepare_ops(self, ops: list, data: routes.Data, ssids: Dict[str, str]) -> list:
        """Fill in what the bridge supplies (desktop environment, network name, auto-restore) and apply the
        saved route's remembered choices to the operations the window left open."""
        env = _env() if any(op["op"] == "bind" for op in ops) else {}
        prepared = []
        for original in ops:
            op = dict(original)
            implicit_policy = op.pop("implicit_policy", False)
            implicit_restore = op.pop("implicit_restore", False)
            saved = routes.find(data, op["iface"], op["app"])
            if implicit_restore and saved:
                op["restore"] = saved.restore
            if op["op"] == "bind":
                if implicit_policy and saved and saved.running_choice != "ask":
                    op["running_policy"] = saved.running_choice
                if op["running_policy"] == "adopt":
                    op = {key: value for key, value in op.items() if key in ("iface", "app", "restore")} | {"op": "adopt"}
                else:
                    op["env"] = env
            op["network"] = ssids.get(op["iface"])
            op["auto_restore"] = data.settings["auto_restore"]
            op["reconnect_on_move"] = data.settings["reconnect_on_move"]
            prepared.append(op)
        return prepared

    def _batch(self, ops: list) -> list:
        data = store().read()
        ssids = self._fresh_ssids()
        keys = [(op["iface"], op["app"]) for op in ops]
        with self._starting_lock:
            self._starting.update(keys)
        try:
            prepared = self._prepare_ops(ops, data, ssids)
            results = helper_client.batch(prepared)
        finally:
            with self._starting_lock:
                self._starting.difference_update(keys)
        self._save_results(ops, prepared, results)
        return results

    def _save_results(self, ops: list, prepared: list, results: list) -> None:
        """Save every route that worked (and the error of every one that failed, so its row can offer Retry)."""
        if not results:
            return
        entries = {entry.binary: entry.name for entry in desktop_entries.scan_desktop_entries()}

        def change(data: routes.Data) -> None:
            for original, op, result in zip(ops, prepared, results):
                if not isinstance(result, dict):
                    continue
                app, iface = op["app"], op["iface"]
                existing = routes.find(data, iface, app)
                name = existing.name if existing else entries.get(app) or os.path.basename(app)
                if result.get("ok") is True:
                    dns = original.get("dns", dnsconf.KEEP)
                    dns_text = (", ".join(dns) if isinstance(dns, list)
                                else existing.dns if dns == dnsconf.KEEP and existing else "")
                    limit = routes.clean_limit(original.get("limit")) if original.get("limit") is not None else (
                        existing.limit if existing else None)
                    routes.save_route(data, routes.Route(
                        app=app, name=name, iface=iface, network=op["network"], dns=dns_text, limit=limit,
                        restore=op["restore"], running_choice=existing.running_choice if existing else "ask",
                        error=None, saved_at=existing.saved_at if existing else 0))
                    routes.add_recent(data, routes.Recent(app, name, iface, dns_text))
                else:
                    error = result.get("error") if isinstance(result.get("error"), dict) else {}
                    if error.get("code") in ("already_running", "needs_restart"):
                        continue        # the window asks the user what to do; nothing failed
                    message = str(error.get("message") or "The route could not be made")[:500]
                    if existing:
                        existing.error = message
                    else:
                        routes.save_route(data, routes.Route(app=app, name=name, iface=iface,
                                                             network=op["network"], restore=op["restore"],
                                                             error=message))
        try:
            store().edit(change)
        except OSError:
            log.warning("cannot save %s", store().path, exc_info=True)

    def _live_row(self, iface: str, app: str) -> Optional[dict]:
        rows = _bindings(state.load_state(), os.getuid())
        return next((row for row in rows if row["iface"] == iface and row["app"] == app), None)

    def _sync_root(self, data: routes.Data, *, force: bool = False) -> bool:
        """Tell root what it needs about this user's routes. Best effort: a cancelled password prompt only
        means the next route or setting change carries it again. Skipped when root has nothing to apply it to."""
        if not (force or data.settings["route_on_start"] or _bindings(state.load_state(), os.getuid())):
            return False
        try:
            helper_client.call("set_route_options", {
                "auto_restore": data.settings["auto_restore"], "route_on_start": data.settings["route_on_start"],
                "reconnect_on_move": data.settings["reconnect_on_move"],
                "routes": [{"iface": r.iface, "app": r.app, "restore": r.restore, "network": r.network}
                           for r in data.routes]})
            return True
        except InterMuxError as exc:
            log.warning("could not tell the helper about the saved routes: %s", exc.message)
            return False

    def _title(self, data: routes.Data, iface: str, network: Optional[str]) -> str:
        lane = data.lanes.get(iface)
        return network or (lane.ssid or lane.title if lane else None) or iface

    def _check_network(self, data: routes.Data, route: routes.Route) -> None:
        """network_missing unless the route's lane is up and on the route's network."""
        info = next((i for i in netinfo.list_interfaces() if i.name == route.iface), None)
        ssid = self._fresh_ssids().get(route.iface)
        if info is None or not info.up or not info.bindable or not restore.same_network(route.network, ssid):
            raise InterMuxError(f"{self._title(data, route.iface, route.network)} is not connected",
                                code="network_missing")

    def _remove_route(self, iface: str, app: str) -> dict:
        data = store().read()
        live = self._live_row(iface, app)
        if live is not None or data.settings["route_on_start"]:
            helper_client.call("remove_route", {"iface": iface, "app": app})

        def change(d: routes.Data) -> None:
            if routes.remove_route(d, iface, app) is None and live is not None:
                # A route made outside the window (the command line): keep it in Recently removed too.
                d.removed.insert(0, routes.Removed(routes.Route(
                    app=app, name=live["name"], iface=iface, network=live.get("network"),
                    restore=live.get("restore", True)), int(time.time())))
                del d.removed[routes.MAX_REMOVED:]
        store().edit(change)
        self._snapshot_dirty.set()
        return {"undo": {"op": "restore_route", "args": {"iface": iface, "app": app}}}

    def _restore_route(self, iface: str, app: str) -> dict:
        route = store().edit(lambda d: routes.restore_removed(d, iface, app) or routes.find(d, iface, app))
        if route is None:
            raise InterMuxError("That route is not saved", code="not_saved")
        data = store().read()
        try:
            self._check_network(data, route)
        except InterMuxError:
            return {}               # the route is back in the list and waits for its network
        error = None
        try:
            helper_client.call("restore_route", {"iface": iface, "app": app})
        except InterMuxError as exc:
            if exc.code != "not_running":
                error = exc
        self._sync_root(store().read())
        if error is not None:
            def note(d: routes.Data) -> None:
                saved = routes.find(d, iface, app)
                if saved:
                    saved.error = error.message[:500]
            store().edit(note)
            raise error
        self._snapshot_dirty.set()
        return {}

    def _forget_route(self, iface: str, app: str) -> dict:
        data = store().read()
        if self._live_row(iface, app) is not None or data.settings["route_on_start"]:
            helper_client.call("remove_route", {"iface": iface, "app": app})
        store().edit(lambda d: routes.forget_route(d, iface, app))
        self._snapshot_dirty.set()
        return {}

    def _start_app(self, iface: str, app: str) -> dict:
        data = store().read()
        route = routes.find(data, iface, app)
        if route is None:
            raise InterMuxError("That route is not saved", code="not_saved")
        self._check_network(data, route)
        op: dict = {"op": "bind", "iface": iface, "app": app, "running_policy": "ask", "restore": route.restore,
                    "dns": dnsconf.parse_servers(route.dns) if route.dns else dnsconf.KEEP}
        if route.limit:
            op["limit"] = dict(route.limit)
        result = self._batch([op])[0]
        if isinstance(result, dict) and result.get("ok") is True:
            return {"pid": (result.get("data") or {}).get("pid")}
        error = result.get("error") if isinstance(result, dict) and isinstance(result.get("error"), dict) else {}
        raise InterMuxError(str(error.get("message") or "The app could not be started"),
                            code=str(error.get("code") or "internal"), data=error.get("data"))

    def _set_settings(self, **changes: bool) -> dict:
        def change(d: routes.Data) -> None:
            d.settings.update(changes)
        store().edit(change)
        data = store().read()
        synced = self._sync_root(data, force="route_on_start" in changes or "reconnect_on_move" in changes)
        self._snapshot_dirty.set()
        return {"settings": dict(data.settings), "synced": synced}

    def _set_route_options(self, iface: str, app: str, **changes: Any) -> dict:
        def change(d: routes.Data) -> bool:
            route = routes.find(d, iface, app)
            if route is None:
                raise InterMuxError("That route is not saved", code="not_saved")
            before = (route.restore, route.network)
            for key, value in changes.items():
                setattr(route, key, value)
            return before != (route.restore, route.network)
        flags_changed = store().edit(change)
        if flags_changed:
            self._sync_root(store().read())
        self._snapshot_dirty.set()
        return {}

    def _restore_now(self, iface: str) -> dict:
        result = helper_client.call("restore_now", {"iface": iface})
        self._snapshot_dirty.set()
        return {"restored": list((result or {}).get("restored", []))}

    def _move_app(self, args: dict) -> dict:
        args = dict(args)
        implicit = args.pop("implicit_policy", False)
        data = store().read()
        saved = routes.find(data, args["iface"], args["app"])
        if implicit and saved and saved.running_choice in ("close", "adopt"):
            args["running_policy"] = saved.running_choice
        network = self._fresh_ssids().get(args["to"])
        restore_flag = saved.restore if saved else True
        result = helper_client.call("move_app", dict(args, env=_env(), network=network, restore=restore_flag))

        def change(d: routes.Data) -> None:
            old = routes.remove_route(d, args["iface"], args["app"])
            if old is not None:
                d.removed = [r for r in d.removed if r.route is not old]
                old.iface, old.network, old.error = args["to"], network, None
                routes.save_route(d, old)
        store().edit(change)
        self._snapshot_dirty.set()
        return result

    def _vpn_action(self, op: str, uuid: str, apps_only: bool = True) -> None:
        conn = next((conn for conn in nm.list_vpns() if conn.uuid.lower() == uuid.lower()), None)
        if conn is None:
            raise NotFoundError("VPN connection not found")
        if op == "vpn_connect":
            nm.connect(conn, apps_only)
        else:
            nm.disconnect(conn)

    def _open_log(self, iface: str, app: str) -> None:
        binding = next((row for row in _bindings(state.load_state(), os.getuid())
                        if row["kind"] == "bound" and row["iface"] == iface and row["app"] == app), None)
        if not binding or not binding["log_path"]:
            raise NotFoundError("No log file is recorded for this binding")
        path = Path(binding["log_path"])
        if not path.is_absolute() or not path.is_file():
            raise NotFoundError("The binding's log file could not be found")
        _open_file(path)

    def _save_report(self) -> dict:
        path = bugreport.write_bug_zip()
        self._reports[str(path)] = path.resolve()
        return {"path": str(path)}

    def _open_report_folder(self, path: str) -> None:
        known = self._reports.get(path)
        if known is None or Path(path).resolve() != known or not known.is_file():
            raise NotFoundError("No report saved by this bridge matches that path")
        _open_file(known.parent)

    def run(self, op: str, args: dict) -> Any:
        if op == "move_app":
            return self._move_app(args)
        if op == "bind":
            result = self._batch(args["ops"])[0]
            self._snapshot_dirty.set()
            if isinstance(result, dict) and result.get("ok") is True:
                return result.get("data")
            error = result.get("error") if isinstance(result, dict) and isinstance(result.get("error"), dict) else {}
            raise InterMuxError(str(error.get("message") or "The route could not be made"),
                                code=str(error.get("code") or "internal"), data=error.get("data"))
        if op in ROUTE_OPS:
            handler = {"remove_route": self._remove_route, "restore_route": self._restore_route,
                       "forget_route": self._forget_route, "start_app": self._start_app,
                       "set_settings": self._set_settings, "set_route_options": self._set_route_options,
                       "restore_now": self._restore_now}[op]
            result = handler(**args)
            self._snapshot_dirty.set()
            return result
        if op in HELPER_OPS:
            if op == "restart_app":
                args = dict(args, env=_env())
            result = helper_client.call(op, args)
            self._snapshot_dirty.set()
            return result
        if op in ("vpn_connect", "vpn_disconnect"):
            result = self._vpn_action(op, **args)
            self._snapshot_dirty.set()
            return result
        dispatch = {
            "snapshot": self.snapshot,
            "apps": _installed_apps,
            "resolve_app": _resolve_app,
            "running_apps": _running_apps,
            "batch": self._batch,
            "passwordless": passwordless.set_from_gui,
            "vpn_list": lambda: [asdict(conn) for conn in nm.list_vpns()],
            "vpn_import": lambda path: {"uuid": nm.import_file(path)},
            "save_report": self._save_report,
            "open_log": self._open_log,
            "open_report": _open_report,
            "open_report_folder": self._open_report_folder,
        }
        result = dispatch[op](**args)
        if op in ("batch", "passwordless", "vpn_import"):
            self._snapshot_dirty.set()
        return result


def _running_apps(paths: list[str]) -> dict:
    uid = os.getuid()
    table = procs.list_procs()
    return {path: len(procs.find_app_procs(path, apps.get_handler(path).comm_names(path), uid=uid, processes=table))
            for path in dict.fromkeys(paths)}


def _open_file(path: Path) -> None:
    result = commands.open_with_desktop(str(path))
    if not result.ok:
        raise InterMuxError(result.stderr or "Could not open the file", code="open_failed")


def _open_report() -> None:
    if not report.open_report_page():
        raise InterMuxError("Could not open the report page", code="open_failed")


def _error(request_id: int | None, exc: InterMuxError) -> dict:
    error = {"code": exc.code, "message": exc.message}
    if exc.data is not None:
        error["data"] = exc.data
    return {"v": VERSION, "id": request_id, "error": error}


def _serve(source: BinaryIO, output: BinaryIO) -> None:
    closed = threading.Event()
    write_lock = threading.Lock()

    def emit(message: dict) -> None:
        if closed.is_set():
            return
        data = (json.dumps(message, separators=(",", ":"), allow_nan=False) + "\n").encode("utf-8")
        try:
            with write_lock:
                if not closed.is_set():
                    remaining = memoryview(data)
                    while remaining:
                        remaining = remaining[output.write(remaining):]
                    output.flush()
        except OSError:
            closed.set()

    service = _Service(emit, closed)

    def worker(requests: queue.Queue) -> None:
        while not closed.is_set():
            request = requests.get()
            if request is None or closed.is_set():
                return
            request_id, op, args = request
            try:
                emit({"v": VERSION, "id": request_id, "result": service.run(op, args)})
            except InterMuxError as exc:
                emit(_error(request_id, exc))
            except Exception:
                log.exception("GUI bridge operation %s failed", op)
                emit(_error(request_id, InterMuxError("Operation failed. See the bridge log.", code="internal")))

    snapshots: queue.Queue = queue.Queue(maxsize=4)
    reads: queue.Queue = queue.Queue(maxsize=32)
    actions: queue.Queue = queue.Queue(maxsize=32)
    workers = {}
    for name, tasks in (("snapshot", snapshots), ("read", reads), ("action", actions)):
        workers[name] = threading.Thread(target=worker, args=(tasks,), name=f"intermux-bridge-{name}", daemon=True)
        workers[name].start()
    threading.Thread(target=service.connect_daemon, name="intermux-bridge-daemon", daemon=True).start()

    try:
        while not closed.is_set():
            line = source.readline(MAX_LINE + 1)
            if not line:
                break
            request_id = None
            try:
                if len(line) > MAX_LINE:
                    while line and not line.endswith(b"\n"):
                        line = source.readline(MAX_LINE + 1)
                    raise ValidationError("request exceeds the size limit")
                obj = json.loads(line.decode("utf-8"), parse_constant=_bad_constant)
                if isinstance(obj, dict) and type(obj.get("id")) is int:
                    request_id = obj["id"]
                request = _parse_request(obj)
                op = request[1]
                tasks = snapshots if op == "snapshot" else reads if op in READ_OPS else actions
                tasks.put_nowait(request)
            except queue.Full:
                emit(_error(request_id, InterMuxError("Too many pending requests", code="busy")))
            except ValidationError as exc:
                emit(_error(request_id, exc))
            except (ValueError, RecursionError):
                emit(_error(request_id, ValidationError("request must be valid UTF-8 JSON")))
    finally:
        # Reads are moot once the window has gone, but a route change already sent (a polkit prompt included)
        # finishes and records its result and history before the bridge exits.
        for tasks in (snapshots, reads):
            _discard(tasks)
            tasks.put_nowait(None)
        deadline = time.monotonic() + ACTION_DRAIN_SECONDS
        try:
            actions.put(None, timeout=ACTION_DRAIN_SECONDS)
        except queue.Full:
            pass
        workers["action"].join(max(0.0, deadline - time.monotonic()))
        closed.set()
        service.close()


def _discard(tasks: queue.Queue) -> None:
    while True:
        try:
            tasks.get_nowait()
        except queue.Empty:
            return


def _bad_constant(value: str) -> None:
    raise ValueError(f"invalid JSON constant: {value}")


def main() -> int:
    if os.getuid() == 0 or os.geteuid() == 0:
        print("The InterMux GUI bridge must run as a regular user.", file=sys.stderr)
        return 1
    with os.fdopen(os.dup(sys.stdout.fileno()), "wb", buffering=0) as output:
        # The protocol owns the copy; fd 1 now goes to stderr, so a stray print from a library or an inherited
        # child process can't corrupt the JSON stream.
        sys.stdout.flush()
        os.dup2(sys.stderr.fileno(), sys.stdout.fileno())
        sys.stdout = sys.stderr
        _serve(sys.stdin.buffer, output)
    return 0
