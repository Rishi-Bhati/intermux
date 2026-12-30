"""Launch, stop and inspect app bindings. Callers hold state.state_lock()."""

from __future__ import annotations

import fcntl
import ipaddress
import logging
import os
import re
import secrets
import shutil
import stat
import subprocess
import time
from dataclasses import asdict
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

from intermux import apps, config, dnsconf, restore, state, subnets
from intermux.apps import firefox
from intermux.errors import (ConflictError, InterMuxError, NotFoundError, PermissionDeniedError,
                             ValidationError)
from intermux.system import adopt as adopt_sys
from intermux.system import arp, commands, firewall, flows, netinfo, netns, procs, routing, shaping, traffic, wifi
from intermux.system.session import UserInfo

log = logging.getLogger("intermux.engine")

RUNUSER = commands.which("runuser") or "/usr/sbin/runuser"
CURL = commands.which("curl") or "/usr/bin/curl"

GRACE = 5.0
LAUNCH_WAIT = 1.5
PUBLIC_DNS = ("1.1.1.1", "9.9.9.9")
TAILSCALE_TABLE = "52"
MAX_ADOPTIONS_PER_USER = 20


def namespace_dns_servers(interface: netinfo.Interface) -> List[str]:
    """DNS servers for a namespace: the bound interface's own gateway first (its router or phone answers
    DNS on that link), then public resolvers. Host resolvers such as Tailscale's 100.100.100.100 are only
    routed through their own interface, so a namespace bound to another interface cannot reach them."""
    gateways = [g for g in interface.gateways if ":" not in g]
    return list(dict.fromkeys(gateways + list(PUBLIC_DNS)))


def order_dns_servers(servers: Sequence[str], answering: Sequence[str]) -> List[str]:
    """Servers that answered the probe first (keeping their order), then the rest; unchanged if none answered."""
    return [s for s in servers if s in answering] + [s for s in servers if s not in answering]


def configure_namespace_dns(ns: str, ns_veth: str, ns_addr: str, servers: List[str]) -> List[str]:
    """Write the namespace resolv.conf (working resolvers first) and redirect stray DNS to the best one.

    Needs the veth, NAT and policy route in place: the probe is sent from inside the namespace, so it only
    counts resolvers reachable through the bound interface. Returns user-facing warnings."""
    warnings: List[str] = []
    iptables = firewall.iptables_cmd()
    try:
        # Let the probe reach every candidate first: the redirect left by an earlier server list would
        # otherwise send the probe to the old first server, and its answer would count for the new one.
        netns.ensure_dns_redirect(ns, servers, ns_veth, ns_addr, iptables)
    except InterMuxError as exc:
        log.warning("DNS redirect in %s failed before the probe: %s", ns, exc)
    try:
        answering = netns.probe_dns(ns, servers)
    except InterMuxError as exc:
        log.warning("DNS probe in %s failed: %s", ns, exc)
        answering = []
    if not answering:
        warnings.append("no DNS server answered through this interface yet; name lookups may fail")
    servers = order_dns_servers(servers, answering)
    netns.write_resolv_conf(ns, servers)
    try:
        netns.write_nsswitch_conf(ns)
    except OSError as exc:
        log.warning("nsswitch.conf for %s failed: %s", ns, exc)
        warnings.append("name lookups may go through the host's resolver instead of this interface's DNS")
    try:
        netns.ensure_dns_redirect(ns, servers, ns_veth, ns_addr, iptables)
    except InterMuxError as exc:
        log.warning("DNS redirect in %s failed: %s", ns, exc)
        warnings.append("DNS may stop working if the host rewrites /etc/resolv.conf")
    return warnings


_RUNNING_POLICIES = ("ask", "close", "separate", "adopt")


# Popen objects of launched apps, keyed by pid. They are polled (reaped) on the next bind or status call
# so that exited apps do not stay zombies of the helper process.
_launched: Dict[int, "subprocess.Popen[bytes]"] = {}


def _reap_launched() -> None:
    """Best-effort poll of previously launched apps so finished ones are reaped."""
    for pid, proc in list(_launched.items()):
        if proc.poll() is not None:
            del _launched[pid]


def tmpdir_path(namespace: str, uid: int) -> str:
    """Per-namespace, per-user TMPDIR path."""
    return f"/tmp/intermux-{namespace}-{uid}"


def build_launch_argv(namespace: str, user: UserInfo, env: Dict[str, str], app_path: str,
                      extra_args: Sequence[str], ip_bin: str = "ip", runuser_bin: str = "runuser") -> List[str]:
    """Build the argv that runs app_path as the user inside the namespace with a clean environment."""
    return [
        ip_bin, "netns", "exec", namespace, runuser_bin, "-u", user.username, "--",
        "env", "-i", *[f"{k}={v}" for k, v in env.items()],
        f"HOME={user.home}", f"USER={user.username}", f"LOGNAME={user.username}",
        f"PATH={config.APP_PATH_ENV}", f"TMPDIR={tmpdir_path(namespace, user.uid)}",
        app_path, *extra_args,
    ]


def bind(app_path: str, iface: str, *, user: UserInfo, env: Dict[str, str],
         running_policy: str = "ask", dns: Any = dnsconf.KEEP,
         keep_profile: Optional[str] = None,
         limit: Optional[Dict[str, Optional[float]]] = None,
         restore_flag: bool = True, network: Optional[str] = None,
         auto_restore: Optional[bool] = None, reconnect_on_move: Optional[bool] = None) -> Dict[str, Any]:
    """Set up the namespace plumbing for iface and launch app_path inside it; records the binding in state.

    dns is dnsconf.KEEP (keep the namespace's servers; automatic for a new one), dnsconf.AUTO (automatic)
    or a list of servers. keep_profile="separate" keeps a separate Firefox profile on restart.
    running_policy "adopt" moves the running copy onto iface without restarting it (see adopt()).
    restore_flag, network and auto_restore are what the watcher needs to put the route back: they come
    from the user's saved route."""
    if running_policy not in _RUNNING_POLICIES:
        raise ValidationError(f"unknown running policy: {running_policy}", code="invalid_request")
    if dns not in (dnsconf.KEEP, dnsconf.AUTO):
        try:
            dns = dnsconf.check_servers(dns)
        except ValueError as exc:
            raise ValidationError(str(exc), code="invalid_request") from exc
    _reap_launched()
    if not os.path.isabs(user.home) or user.home == "/" or not os.path.isdir(user.home):
        raise ValidationError(f"the home directory {user.home} of user {user.username} does not exist; "
                              "InterMux needs it to write the application log", code="no_home")

    interface = _find_interface(iface)
    if not interface.bindable:
        raise ConflictError(f"interface {iface} cannot be bound (needs an up IPv4 address and a default route)",
                            code="not_bindable")

    handler = apps.get_handler(app_path)
    st = state.load_state(config.STATE_FILE)
    _refuse_released_lane(st, iface)
    binding = st.find_binding(iface, app_path)
    if binding is not None:
        _check_binding_owner(binding, user.uid,
                             "another user is already running this app on this interface")
    # Bind can also change these shared settings, so apply the same ownership rule as their actions.
    if dns != dnsconf.KEEP or limit is not None:
        _check_iface_owner(st, iface, user.uid)
    profile_mode = "default"
    running = procs.find_app_procs(app_path, handler.comm_names(app_path), uid=user.uid)
    # Anything alive inside the namespace of an existing binding of this app counts as running too:
    # scripts and wrappers often have a process name that differs from the app path.
    known = {p.pid for p in running}
    extra = [pid for pid in _bound_app_pids(st, app_path, user.uid) if pid not in known]
    pids = [p.pid for p in running] + extra
    if pids:
        if running_policy == "ask":
            raise ConflictError("application is already running", code="already_running", data={"pids": pids})
        if running_policy == "adopt":
            try:
                return adopt(iface, app_path, user=user, restore_flag=restore_flag, network=network,
                             auto_restore=auto_restore, reconnect_on_move=reconnect_on_move)
            except NotFoundError as exc:
                if exc.code != "not_running":
                    raise
                raise ConflictError(f"{os.path.basename(app_path)} was started inside its own network, so it "
                                    "cannot move without restarting; close and reopen it",
                                    code="needs_restart", data={"pids": pids}) from exc
        if running_policy == "close":
            survivors = procs.terminate(procs.descendants(pids, uid=user.uid), grace=GRACE)
            if survivors:
                raise ConflictError("application did not exit after close request",
                                    code="still_running", data={"pids": survivors})
        else:
            profile_mode = "separate"
    if keep_profile == "separate":
        profile_mode = "separate"
    _drop_dead_moved(st, iface, app_path)
    _refuse_moved_lane(st, iface, app_path)

    if isinstance(dns, list):
        st.dns[iface] = dns
    elif dns == dnsconf.AUTO:
        st.dns.pop(iface, None)
    # A limit given with the bind is in force before the app starts (it is applied with the plumbing).
    if limit is not None:
        if limit.get("down") or limit.get("up"):
            st.limits[iface] = {"down": limit.get("down"), "up": limit.get("up")}
        else:
            st.limits.pop(iface, None)

    if iface in st.subnets:
        subnet = ipaddress.IPv4Network(st.subnets[iface])
    else:
        subnet = subnets.pick_subnet(_used_networks(st), preferred=None)
    # Record the subnet before building anything so a failure can always be found and torn down.
    st.subnets[iface] = str(subnet)
    state.save_state(st, config.STATE_FILE)

    ns = netns.namespace_name(iface)
    try:
        return _bind_plumbed(st, app_path, iface, interface, handler, subnet, ns, profile_mode,
                             user=user, env=env, restore_flag=restore_flag, network=network,
                             auto_restore=auto_restore, reconnect_on_move=reconnect_on_move)
    except BaseException:
        _rollback_bind(st, iface, subnet, ns)
        raise


def _rollback_bind(st: state.State, iface: str, subnet: ipaddress.IPv4Network, ns: str) -> None:
    """Undo the plumbing of a failed bind unless a binding or a live process still uses it."""
    try:
        if st.bindings_for_iface(iface) or procs.pids_in_netns(ns):
            return
        _safe(_teardown_iface, iface, str(subnet))
        st.forget_iface(iface)
        if not st.bindings:
            st.ip_forward_prev = None
        _sync_arp(st)
        state.save_state(st, config.STATE_FILE)
    except Exception as exc:  # never mask the original failure
        log.warning("rollback of the failed bind on %s failed: %s", iface, exc)


def _bind_plumbed(st: state.State, app_path: str, iface: str, interface: netinfo.Interface, handler: Any,
                  subnet: ipaddress.IPv4Network, ns: str, profile_mode: str, *, user: UserInfo,
                  env: Dict[str, str], restore_flag: bool = True, network: Optional[str] = None,
                  auto_restore: Optional[bool] = None,
                  reconnect_on_move: Optional[bool] = None) -> Dict[str, Any]:
    host_v, ns_v = netns.veth_names(iface)
    gateway = interface.gateways[0] if interface.gateways else None
    host_addr = subnets.host_ip(subnet)
    netns.ensure_namespace(ns)
    netns.ensure_veth(ns, host_v, ns_v, f"{host_addr}/{subnet.prefixlen}",
                      f"{subnets.ns_ip(subnet)}/{subnet.prefixlen}", str(host_addr))
    # Forwarding is switched on at every bind (it may have been reset since the last one, e.g. by a reboot).
    # Only the first value seen is recorded; it is never written back (Docker, libvirt or Tailscale may rely on it).
    previous = firewall.enable_forwarding()
    if st.ip_forward_prev is None:
        st.ip_forward_prev = previous
    firewall.ensure_nat(subnet, iface)
    # A new route on this interface leaves through the interface itself, whatever an older route did.
    if st.egress.pop(iface, None) is not None:
        firewall.remove_masquerades_except(subnet, iface)
    warnings: List[str] = []
    if not firewall.trust_veth(host_v):
        warnings.append("firewalld did not accept the InterMux link into its trusted zone; "
                        "it may block this application's traffic")
    index = subnets.index_of(subnet)
    table = config.TABLE_BASE + index
    priority = config.PRIORITY_BASE + index
    routing.ensure_policy(subnet, iface, table, priority, gateway, host_v)
    _sync_arp(st)
    warnings += configure_namespace_dns(ns, ns_v, str(subnets.ns_ip(subnet)),
                                        st.dns.get(iface) or namespace_dns_servers(interface))
    warnings += _apply_limits(iface, st.limits.get(iface))
    state.save_state(st, config.STATE_FILE)

    if handler.name == "firefox" and profile_mode == "default" and firefox.default_profile_dir(user.home) is None:
        warnings.append("Firefox profile: default profile not found; a new profile will be used")

    ctx = apps.LaunchContext(user=user, iface=iface, profile_mode=profile_mode)
    handler.prepare(ctx, app_path)
    argv = build_launch_argv(ns, user, env, app_path, handler.extra_args(ctx), ip_bin=commands.ip_bin(), runuser_bin=RUNUSER)

    app_name = os.path.basename(app_path)
    _ensure_tmpdir(user, ns)
    try:
        log_fd, log_path = _open_log(user, f"{app_name}-{iface}.log")
    except OSError as exc:
        raise ConflictError(f"cannot write the application log under {user.home}: {exc.strerror or exc}",
                            code="log_unwritable") from exc
    try:
        proc = subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=log_fd, stderr=subprocess.STDOUT,
                                start_new_session=True, close_fds=True, env=commands.desktop_env())
    finally:
        os.close(log_fd)
    _launched[proc.pid] = proc
    time.sleep(LAUNCH_WAIT)
    exited = proc.poll()
    if exited is not None:
        _launched.pop(proc.pid, None)
        if not launch_handed_off(exited, bool(procs.pids_in_netns(ns))):
            raise ConflictError("application exited immediately; see log", code="launch_failed",
                                data={"log_path": log_path})
        warnings.append("the launched process exited normally while the application keeps running in "
                        "its namespace")

    binding = state.Binding(
        iface=iface, app=app_path, app_name=app_name, namespace=ns, subnet=str(subnet),
        table=table, priority=priority, profile_mode=profile_mode, log_path=log_path,
        created_at=datetime.now(timezone.utc).isoformat(timespec="seconds"), pid=proc.pid,
        uid=user.uid, restore=restore_flag, network=network,
    )
    st.bindings = [b for b in st.bindings if not (b.iface == iface and b.app == app_path)]
    st.bindings.append(binding)
    _remember_route(st, user.uid, iface, app_path, restore_flag, network, auto_restore, reconnect_on_move)
    state.save_state(st, config.STATE_FILE)
    return {"binding": asdict(binding), "pid": proc.pid, "log_path": log_path, "warnings": warnings}


def launch_handed_off(returncode: int, namespace_busy: bool) -> bool:
    """True when a launched process that already exited counts as a success: it exited with status 0
    (a wrapper that forked the real app) and processes remain in the namespace."""
    return returncode == 0 and namespace_busy


def binding_owner(b: state.Binding) -> Optional[int]:
    """Recorded owner, or the real uid of a live launch process for older state."""
    if b.uid is not None:
        return b.uid
    if b.pid is None:
        return None
    # Legacy launch pids can be reused; only a process still in the recorded namespace identifies its owner.
    inode = procs.netns_inode(b.namespace)
    if inode is None or procs._netns(b.pid) != inode:
        return None
    ids = procs._status_ids(b.pid)
    return ids[1] if ids is not None else None


def _check_binding_owner(b: state.Binding, uid: int,
                         message: str = "this app was started by another user") -> None:
    owner = binding_owner(b)
    if owner is not None and owner != uid:
        raise PermissionDeniedError(message)


def _other_users_on_iface(st: state.State, iface: str, uid: Optional[int]) -> bool:
    if uid is None:
        return False
    for b in st.bindings_for_iface(iface):
        owner = binding_owner(b)
        if owner is not None and owner != uid:
            return True
    return any(a.uid != uid for a in st.adoptions_for_iface(iface))


def _check_iface_owner(st: state.State, iface: str, uid: Optional[int]) -> None:
    if _other_users_on_iface(st, iface, uid):
        raise PermissionDeniedError("other users have apps on this interface")


def stop_app(iface: str, app: str, *, uid: Optional[int] = None) -> Dict[str, Any]:
    """Terminate the app's processes owned by uid inside the binding's namespace; the binding itself is kept."""
    if uid is None:
        raise ValidationError("uid is required")
    st = state.load_state(config.STATE_FILE)
    binding = st.find_binding(iface, app)
    if binding is None:
        raise NotFoundError(f"no binding for {app} on {iface}")
    _check_binding_owner(binding, uid)
    pids = _binding_pids(st, binding, uid)
    if not pids:
        return {"stopped": [], "still_running": []}
    targets = procs.descendants(pids, uid=uid)
    survivors = procs.terminate(targets, grace=GRACE)
    return {"stopped": [p for p in targets if p not in survivors], "still_running": survivors}


def kill_app(app: str, force: bool = False, *, uid: Optional[int] = None) -> Dict[str, Any]:
    """Terminate every host instance of app owned by uid (and its children), optionally with SIGKILL."""
    if uid is None:
        raise ValidationError("uid is required")
    found = procs.find_app_procs(app, apps.get_handler(app).comm_names(app), uid=uid)
    if not found:
        return {"stopped": [], "still_running": []}
    targets = procs.descendants([p.pid for p in found], uid=uid)
    survivors = procs.terminate(targets, grace=GRACE, force=force)
    return {"stopped": [p for p in targets if p not in survivors], "still_running": survivors}


def verify(iface: str) -> Dict[str, Any]:
    """Report the public IP seen from the interface's namespace; network failures are returned, not raised."""
    ns = netns.namespace_name(iface)
    if not netns.namespace_exists(ns):
        raise NotFoundError(f"namespace for {iface} is not up")
    res = commands.run([commands.ip_bin(), "netns", "exec", ns, CURL, "-4", "-s", "--max-time", "8", config.PUBLIC_IP_URL])
    if not res.ok:
        error = res.stderr.strip() or f"curl exited with status {res.returncode}"
        return {"iface": iface, "public_ip": None, "error": error}
    try:
        public_ip = str(ipaddress.ip_address(res.stdout.strip()))
    except ValueError:
        return {"iface": iface, "public_ip": None, "error": "public IP service returned an invalid address"}
    return {"iface": iface, "public_ip": public_ip, "error": None}


def status() -> List[Dict[str, Any]]:
    """Describe every binding in state with its running pids, namespace and NAT state."""
    _reap_launched()
    st = state.load_state(config.STATE_FILE)
    nat_lines = firewall.list_intermux_rules()
    result: List[Dict[str, Any]] = []
    for b in st.bindings:
        result.append({
            "iface": b.iface,
            "app": b.app,
            "app_name": b.app_name,
            "namespace": b.namespace,
            "subnet": b.subnet,
            "profile_mode": b.profile_mode,
            "log_path": b.log_path,
            "running_pids": _binding_pids(st, b),
            "namespace_up": netns.namespace_exists(b.namespace),
            "nat_present": any(b.subnet in line.split() for line in nat_lines),
            "dns": list(st.dns.get(b.iface, [])),
            "limit": dict(st.limits.get(b.iface, {})),
            "traffic": namespace_traffic(b.iface),
        })
    return result


def namespace_traffic(iface: str) -> Optional[Dict[str, int]]:
    """Bytes the namespace of iface downloaded and uploaded since it was created, from its host veth."""
    host_v = netns.veth_names(iface)[0]
    counters = traffic.read_counters([host_v]).get(host_v)
    if counters is None:
        return None
    down, up = traffic.veth_sample(counters)
    return {"down": down, "up": up}


# ---------------------------------------------------------------------------
# Per-namespace settings and control
# ---------------------------------------------------------------------------

def _require_namespace(st: state.State, iface: str) -> Tuple[ipaddress.IPv4Network, str]:
    """The subnet and namespace of iface; NotFoundError when InterMux has no namespace for it."""
    cidr = st.subnets.get(iface)
    ns = netns.namespace_name(iface)
    if cidr is None or not netns.namespace_exists(ns):
        raise NotFoundError(f"InterMux has no namespace for {iface}; route an app through it first",
                            code="no_namespace")
    return ipaddress.IPv4Network(cidr), ns


def _apply_limits(iface: str, limit: Optional[Dict[str, Optional[float]]]) -> List[str]:
    """Shape the veth pair of iface's namespace; returns warnings instead of failing a bind."""
    if not limit or not (limit.get("down") or limit.get("up")):
        return []
    host_v, ns_v = netns.veth_names(iface)
    try:
        shaping.set_limit(host_v, limit.get("down"))
        shaping.set_limit(ns_v, limit.get("up"), namespace=netns.namespace_name(iface))
    except InterMuxError as exc:
        log.warning("bandwidth limit on %s failed: %s", iface, exc)
        return [f"the bandwidth limit could not be applied: {exc.message}"]
    return []


def set_limit(iface: str, down: Optional[float], up: Optional[float], *,
              uid: Optional[int] = None) -> Dict[str, Any]:
    """Limit the download and upload of iface's namespace (Mbit/s; None removes that limit)."""
    st = state.load_state(config.STATE_FILE)
    _check_iface_owner(st, iface, uid)
    _require_namespace(st, iface)
    host_v, ns_v = netns.veth_names(iface)
    shaping.set_limit(host_v, down)
    shaping.set_limit(ns_v, up, namespace=netns.namespace_name(iface))
    if down or up:
        st.limits[iface] = {"down": down, "up": up}
    else:
        st.limits.pop(iface, None)
    state.save_state(st, config.STATE_FILE)
    return {"iface": iface, "down": down, "up": up}


def set_dns(iface: str, dns: Any, *, uid: Optional[int] = None) -> Dict[str, Any]:
    """Change the DNS servers of iface's namespace: dnsconf.AUTO or a list of servers.

    resolv.conf is rewritten and stray DNS is redirected to the new servers, so apps that are already
    running pick the change up (apps with their own DNS-over-HTTPS keep using that)."""
    st = state.load_state(config.STATE_FILE)
    _check_iface_owner(st, iface, uid)
    subnet, ns = _require_namespace(st, iface)
    if dns == dnsconf.AUTO:
        st.dns.pop(iface, None)
        servers = namespace_dns_servers(_find_interface(iface))
    else:
        try:
            servers = dnsconf.check_servers(dns)
        except ValueError as exc:
            raise ValidationError(str(exc)) from exc
        st.dns[iface] = servers
    _host_v, ns_v = netns.veth_names(iface)
    warnings = configure_namespace_dns(ns, ns_v, str(subnets.ns_ip(subnet)), servers)
    state.save_state(st, config.STATE_FILE)
    return {"iface": iface, "servers": servers, "automatic": iface not in st.dns, "warnings": warnings}


def restart_app(iface: str, app: str, *, user: UserInfo, env: Dict[str, str]) -> Dict[str, Any]:
    """Stop the app's processes in iface's namespace and start it again there with the same profile."""
    st = state.load_state(config.STATE_FILE)
    binding = st.find_binding(iface, app)
    if binding is None:
        raise NotFoundError(f"no binding for {app} on {iface}")
    _check_binding_owner(binding, user.uid)
    stopped = stop_app(iface, app, uid=user.uid)
    if stopped["still_running"]:
        raise ConflictError("the application did not exit, so it was not restarted", code="still_running",
                            data={"pids": stopped["still_running"]})
    keep = "separate" if binding.profile_mode == "separate" else None
    # "ask", never "close": a copy the user runs outside InterMux must not be closed by a restart. If one
    # is running, the caller gets already_running and can decide.
    policy = "separate" if keep else "ask"
    return _bind_again(app, iface, user=user, env=env, policy=policy, keep=keep,
                       restore_flag=binding.restore, network=binding.network)


def _bind_again(app: str, iface: str, *, user: UserInfo, env: Dict[str, str], policy: str,
                keep: Optional[str], restore_flag: bool = True, network: Optional[str] = None) -> Dict[str, Any]:
    """bind() for restart and move, with a clear message when another copy runs outside InterMux."""
    try:
        return bind(app, iface, user=user, env=env, running_policy=policy, keep_profile=keep,
                    restore_flag=restore_flag, network=network)
    except ConflictError as exc:
        if exc.code != "already_running":
            raise
        raise ConflictError(f"{os.path.basename(app)} was stopped, but another copy is running outside "
                            "InterMux; close it, then route the app again", code="already_running",
                            data=exc.data) from exc


_KEEP_OLD_WARNING = "connections the app already had open keep their old route until they close; new connections use "


def _move_adoption(iface: str, app: str, to: str, *, user: UserInfo, restore_flag: bool,
                   network: Optional[str]) -> Dict[str, Any]:
    """Move a running app without restarting it: an adoption just points at another interface."""
    target = _find_interface(to)
    if not target.bindable:
        raise ConflictError(f"interface {to} cannot be bound (needs an up IPv4 address and a way out)",
                            code="not_bindable")
    st = state.load_state(config.STATE_FILE)
    mine = [a for a in st.adoptions if a.iface == iface and a.app == app and a.uid == user.uid]
    if not mine:
        binding = st.find_binding(iface, app)
        if binding is not None:
            return _move_namespace_route(st, binding, to, user=user, restore_flag=restore_flag, network=network)
        # Running outside InterMux: route it onto the new interface.
        return dict(adopt(to, app, user=user, restore_flag=restore_flag, network=network), moved_from=iface)
    if any(a.iface == to and a.app == app and a.uid == user.uid for a in st.adoptions):
        raise ConflictError("the app already uses that interface", code="already_adopted")
    gateway = target.gateways[0] if target.gateways else None
    for a in mine:
        adopt_sys.apply_policy(a.slot, to, gateway)
        adopt_sys.apply_nft(a.slot, a.group, to)
        a.iface, a.egress, a.paused, a.network, a.restore = to, None, False, network, restore_flag
    _sync_arp(st)
    _drop_saved(st, user.uid, iface, app)
    st.upsert_saved_route(user.uid, to, app, restore_flag, network)
    warnings: List[str] = []
    for a in mine:
        warnings += _reset_adoption(st, a)
    state.save_state(st, config.STATE_FILE)
    result = {"moved_from": iface, "adoption": asdict(mine[0]), "moved_pids": list(mine[0].pids)}
    if warnings:
        result["warnings"] = warnings
    elif not _reconnect_wanted(st, [user.uid]):
        result["warnings"] = [_KEEP_OLD_WARNING + to]
    return result


def _move_namespace_route(st: state.State, binding: state.Binding, to: str, *, user: UserInfo,
                          restore_flag: bool, network: Optional[str]) -> Dict[str, Any]:
    """Move an app that InterMux started without restarting it. It cannot change namespace, so the namespace's
    way out is pointed at `to` (the same machinery as a retargeted route) and the binding is handled as a route
    on `to` from now on. Moving it back to the interface of its namespace puts the normal way out back. Only
    possible while the app is alone in its namespace."""
    _check_binding_owner(binding, user.uid)
    name = binding.app_name
    if binding.released:
        raise NotFoundError(f"{name} is not routed on {binding.lane}", code="not_running")
    if not _binding_live(st, binding):
        raise NotFoundError(f"{name} is not running", code="not_running")
    peers = namespace_peers(st, binding)
    if peers:
        raise ConflictError(f"{name} shares its network with {', '.join(o.app_name for o in peers)}, so it cannot "
                            "move without restarting; close and reopen it", code="needs_restart",
                            data={"apps": [o.app for o in peers]})
    if st.find_binding(to, binding.app) is not None or any(
            a.iface == to and a.app == binding.app and a.uid == user.uid for a in st.adoptions):
        raise ConflictError("the app already uses that interface", code="already_adopted")
    lane = binding.lane
    if to == binding.iface:
        binding.moved_to = None
        st.egress.pop(binding.iface, None)
    else:
        binding.moved_to = to
        st.egress[binding.iface] = to
    binding.restore, binding.network = restore_flag, network
    _apply_lane(st, binding.iface)
    _sync_arp(st)
    _drop_saved(st, user.uid, lane, binding.app)
    st.upsert_saved_route(user.uid, to, binding.app, restore_flag, network)
    warnings = _reset_lane(st, [binding])
    if not _reconnect_wanted(st, [user.uid]):
        warnings = [_KEEP_OLD_WARNING + to]
    state.save_state(st, config.STATE_FILE)
    return {"moved_from": lane, "live": True, "binding": asdict(binding),
            "moved_pids": _binding_pids(st, binding, user.uid), "warnings": warnings}


def move_app(iface: str, app: str, to: str, *, user: UserInfo, env: Dict[str, str],
             running_policy: str = "close", restore_flag: bool = True,
             network: Optional[str] = None) -> Dict[str, Any]:
    """Move an app to another interface. "close" (the default): stop it in iface's namespace and start it
    in to's. "adopt": move it without restarting (only possible for an app that was routed while running).

    With "close" the app restarts (a namespace's routing belongs to its interface). The old binding is
    dropped, and the old namespace is torn down when nothing else uses it."""
    if to == iface:
        raise ValidationError("the app already uses that interface")
    if running_policy == "adopt":
        return _move_adoption(iface, app, to, user=user, restore_flag=restore_flag, network=network)
    st = state.load_state(config.STATE_FILE)
    binding = st.find_binding(iface, app)
    if binding is None:
        raise NotFoundError(f"no binding for {app} on {iface}")
    _check_binding_owner(binding, user.uid)
    destination = st.find_binding(to, app)
    if destination is not None:
        _check_binding_owner(destination, user.uid,
                             "another user is already running this app on this interface")
    target = _find_interface(to)
    if not target.bindable:
        raise ConflictError(f"interface {to} cannot be bound (needs an up IPv4 address and a way out)",
                            code="not_bindable")
    stopped = stop_app(iface, app, uid=user.uid)
    if stopped["still_running"]:
        raise ConflictError("the application did not exit, so it was not moved", code="still_running",
                            data={"pids": stopped["still_running"]})
    keep = "separate" if binding.profile_mode == "separate" else None
    result = _bind_again(app, to, user=user, env=env, policy="separate" if keep else "ask", keep=keep,
                         restore_flag=binding.restore if restore_flag else False, network=network)
    st = state.load_state(config.STATE_FILE)
    _drop_saved(st, user.uid, iface, app)
    st.bindings = [b for b in st.bindings if not (b.lane == iface and b.app == app)]
    ns_iface = binding.iface
    cidr = st.subnets.get(ns_iface)
    if cidr is not None and not st.bindings_for_iface(ns_iface) and not procs.pids_in_netns(binding.namespace):
        _safe(_teardown_iface, ns_iface, cidr)
        st.forget_iface(ns_iface)
    _sync_arp(st)
    state.save_state(st, config.STATE_FILE)
    return dict(result, moved_from=iface)


def remove_namespace(iface: str, *, uid: int) -> Dict[str, Any]:
    """Stop everything uid runs in iface's namespace (InterMux-started or not), then remove the namespace
    with its routes, NAT rules and bindings. Processes of other users keep it alive and are reported."""
    st = state.load_state(config.STATE_FILE)
    cidr = st.subnets.get(iface)
    ns = netns.namespace_name(iface)
    if cidr is None and not st.bindings_for_iface(iface):
        raise NotFoundError(f"InterMux has no namespace for {iface}", code="no_namespace")
    table = procs.list_procs()
    ino = procs.netns_inode(ns)
    mine = [p.pid for p in table if ino is not None and p.netns == ino and p.uid == uid]
    survivors = procs.terminate(procs.descendants(mine, uid=uid), grace=GRACE) if mine else []
    left = procs.pids_in_netns(ns)
    if left:
        return {"iface": iface, "removed": False, "still_running": survivors or list(left)}
    names = [b.app_name for b in st.bindings_for_iface(iface)]
    st.bindings = [b for b in st.bindings if b.iface != iface]
    if cidr is not None:
        _teardown_iface(iface, cidr)
    st.forget_iface(iface)
    if not st.bindings:
        st.ip_forward_prev = None
    _sync_arp(st)
    state.save_state(st, config.STATE_FILE)
    return {"iface": iface, "removed": True, "apps": names, "still_running": []}


def teardown_idle() -> Dict[str, Any]:
    """Drop bindings whose application is gone (own pid tree, or an empty namespace) and tear down interfaces left without bindings."""
    st = state.load_state(config.STATE_FILE)
    removed: List[str] = []
    for a in list(st.adoptions):
        if adopt_sys.read_group_pids_or_none(a.group) != []:   # members left, or unreadable: keep it
            continue
        _release_plumbing(a, [])
        st.adoptions.remove(a)
        removed.append(f"{a.app_name}/{a.iface} (adopted)")
    cidr_for: Dict[str, str] = dict(st.subnets)
    for b in list(st.bindings):
        if _binding_live(st, b):
            continue
        st.bindings.remove(b)
        cidr_for.setdefault(b.iface, b.subnet)
        removed.append(f"{b.app_name}/{b.iface}")

    active = {b.iface for b in st.bindings}
    torn: List[str] = []
    for iface in sorted(cidr_for):
        if iface in active or procs.pids_in_netns(netns.namespace_name(iface)):
            continue
        _teardown_iface(iface, cidr_for[iface])
        st.forget_iface(iface)
        torn.append(iface)

    if not st.bindings:
        st.ip_forward_prev = None       # forwarding itself is left on: other services may depend on it
    _sync_arp(st)
    state.save_state(st, config.STATE_FILE)
    return {"removed": removed, "torn_down_ifaces": torn}


def refresh_routes(full: bool = True) -> Dict[str, Any]:
    """Re-add the policy route of every bound interface whose route the kernel dropped (link flap, roam,
    tether re-plug) or whose gateway changed. Interfaces that are down are left on their unreachable fallback.

    A namespace whose way out was changed (st.egress: another interface, the default network, or blocked) is
    kept on that way. With `full`, also re-add the NAT and forwarding rules, IPv4 forwarding and the firewalld
    trusted-zone entry, which a firewall reload or restart removes. Each check is idempotent; the watcher runs
    the full pass less often because it costs more."""
    st = state.load_state(config.STATE_FILE)
    try:
        current = {i.name: i for i in netinfo.list_interfaces()}
    except (InterMuxError, OSError) as exc:
        log.warning("cannot list interfaces: %s", exc)
        return {"refreshed": []}
    refreshed: List[str] = []
    for iface, cidr in sorted(st.subnets.items()):
        net = ipaddress.IPv4Network(cidr)
        index = subnets.index_of(net)
        host_v = netns.veth_names(iface)[0]
        table = config.TABLE_BASE + index
        target = st.egress.get(iface)
        if target == "":
            # Blocked on purpose (the network is away): keep only the fallback, whatever came up since.
            if not routing.paused_table_ok(
                    commands.json_cmd([commands.ip_bin(), "-j", "route", "show", "table", str(table)]), net, host_v):
                if _safe(routing.pause_policy, net, table, config.PRIORITY_BASE + index, host_v):
                    refreshed.append(iface)
            continue
        if target == state.DEFAULT_EGRESS:
            way = routing.main_default()
            dev, gateway = (way["dev"], way["gateway"]) if way else (None, None)
            interface = current.get(dev) if dev else None
        else:
            dev = target or iface
            interface = current.get(dev)
            gateway = (interface.gateways[0] if interface is not None and interface.gateways else None)
        if interface is None or dev is None or (target != state.DEFAULT_EGRESS and not interface.bindable):
            continue
        if target == state.DEFAULT_EGRESS and interface.gateways:
            gateway = interface.gateways[0]
        if full and os.path.exists(f"/sys/class/net/{host_v}"):
            _safe(firewall.enable_forwarding)
            _safe(firewall.ensure_nat, net, dev)
            try:
                if not firewall.trust_veth(host_v):
                    log.warning("firewalld did not accept %s into its trusted zone", host_v)
            except (InterMuxError, OSError) as exc:
                log.warning("cannot check firewalld for %s: %s", host_v, exc)
        if routing.policy_route_present(table, net, dev, gateway, host_v):
            continue
        if _safe(routing.ensure_policy, net, dev, table, config.PRIORITY_BASE + index, gateway, host_v):
            refreshed.append(iface)
            log.info("re-added the policy route for %s via %s", iface, gateway)
    state_changed = _sync_arp(st, current=current)
    if st.flow_resets and _expire_flow_resets(st):
        state_changed = True
    if state_changed:
        state.save_state(st, config.STATE_FILE)
    return {"refreshed": refreshed}


def reset(kill_apps: bool = False, uid: Optional[int] = None) -> Dict[str, Any]:
    """Remove InterMux plumbing and state unused by other users; root without uid resets all.

    kill_apps terminates processes in InterMux namespaces, but only those owned by uid (and their
    uid-owned descendants). If uid is None, no process is killed even when kill_apps is True.
    """
    _reap_launched()
    st = state.load_state(config.STATE_FILE)
    ifaces = set(st.subnets) | {b.iface for b in st.bindings} | {a.iface for a in st.adoptions}
    foreign_ifaces = {iface for iface in ifaces if _other_users_on_iface(st, iface, uid)}
    foreign_namespaces = {netns.namespace_name(iface) for iface in foreign_ifaces} | {
        b.namespace for b in st.bindings if b.iface in foreign_ifaces}
    kept_adoptions = [a for a in st.adoptions if uid is not None and a.uid != uid]
    namespaces = _unique(netns.list_namespaces_matching() + [b.namespace for b in st.bindings])
    veths = _unique(netns.list_veths_matching() + [netns.veth_names(b.iface)[0] for b in st.bindings])

    still_running: List[str] = []
    if kill_apps and uid is not None:
        table = procs.list_procs()
        pids: List[int] = []
        for ns in namespaces:
            ino = procs.netns_inode(ns)
            if ino is not None:
                pids.extend(p.pid for p in table if p.netns == ino and p.uid == uid)
        if pids:
            still_running = procs.terminate(procs.descendants(_unique(pids), uid=uid), grace=GRACE)

    # A namespace that still holds processes is kept: removing it would strand those apps with no
    # network, and a later reset could not find them. Their bindings, veth, policy and NAT rules stay.
    busy = [ns for ns in namespaces if ns in foreign_namespaces or procs.pids_in_netns(ns)]
    kept_bindings = [b for b in st.bindings if b.namespace in busy]
    dropped_bindings = [b for b in st.bindings if b.namespace not in busy]
    # A busy namespace keeps its plumbing even when no binding records it (state lost, launch interrupted):
    # its host veth shares the namespace's suffix, and its subnet may still be known from state.
    kept_ifaces_all = foreign_ifaces | {b.iface for b in kept_bindings} | {
        iface for iface in st.subnets if netns.namespace_name(iface) in busy}
    kept_subnets = {b.subnet for b in kept_bindings} | {
        cidr for iface, cidr in st.subnets.items() if iface in kept_ifaces_all}
    kept_veths = {"veth0_" + ns[len("ns_"):] for ns in busy if ns.startswith("ns_")} | {
        netns.veth_names(iface)[0] for iface in foreign_ifaces}

    for a in st.adoptions:
        if uid is None or a.uid == uid:
            _safe(_release_plumbing, a, [])
    kept_slots = {a.slot for a in kept_adoptions}
    for table_name in _safe_list(adopt_sys.list_nft_tables):
        slot_text = table_name[len("intermux_adopt"):]
        if slot_text.isdigit() and int(slot_text) not in kept_slots:
            _safe(adopt_sys.delete_nft, int(slot_text))

    for b in dropped_bindings:
        _safe(_teardown_binding_plumbing, b)

    # Veths leave firewalld's trusted zone and are deleted while they still exist, before their namespace.
    for veth in veths:
        if veth not in kept_veths:
            _safe(firewall.untrust_veth, veth)
            _safe(netns.delete_veth, veth)
    for ns in namespaces:
        if ns not in busy:
            _safe(netns.delete_namespace, ns)
            _safe(_remove_tmpdirs, ns)
    _safe(_remove_stale_etc_netns, _unique(busy + sorted(foreign_namespaces)))

    rules = [r for r in routing.intermux_rules()
             if str(routing.rule_src_network(r)) not in kept_subnets]
    for rule in rules:
        _safe(_remove_rule, rule)

    nat_lines = [line for line in firewall.list_intermux_rules()
                 if not any(subnet in line.split() for subnet in kept_subnets)]
    for line in nat_lines:
        _safe(firewall.delete_rule_line, line)

    # ip_forward is deliberately not restored (main never did): writing 0 here can cut off Docker,
    # libvirt or a Tailscale exit node that also need forwarding.
    # The global sweep has no owner information and would delete live foreign adoption rules.
    if not kept_adoptions:
        _safe(adopt_sys.sweep_leftovers)
        _safe(flows.drop_window, None)

    kept_ifaces = kept_ifaces_all
    kept_state = state.State(
        bindings=kept_bindings,
        adoptions=kept_adoptions,
        subnets={iface: cidr for iface, cidr in st.subnets.items() if iface in kept_ifaces},
        ip_forward_prev=st.ip_forward_prev if kept_bindings else None,
        dns={k: v for k, v in st.dns.items() if k in kept_ifaces},
        limits={k: v for k, v in st.limits.items() if k in kept_ifaces},
        egress={k: v for k, v in st.egress.items() if k in kept_ifaces},
        user_settings=st.user_settings,
        saved_routes=[r for r in st.saved_routes if uid is not None and r.uid != uid],
        events=st.events,
        last_event_id=st.last_event_id,
        flow_resets={key: until for key, until in st.flow_resets.items()
                     if (key == state.RESET_HOST_KEY and kept_adoptions) or key[len("ns:"):] in busy},
        arp_prev={k: dict(v) for k, v in st.arp_prev.items()},
    )
    _sync_arp(kept_state)
    state.save_state(kept_state, config.STATE_FILE)
    return {"namespaces": [ns for ns in namespaces if ns not in busy], "veths": veths,
            "rules": len(rules), "nat_rules": len(nat_lines), "still_running": still_running,
            "kept_namespaces": busy, "kept_apps": [b.app_name for b in kept_bindings],
            "kept_for_other_users": len(foreign_ifaces)}


def _remove_stale_etc_netns(keep: Sequence[str]) -> None:
    """Remove /etc/netns/ns_<hex> directories whose namespace no longer exists (left by earlier versions
    or by a namespace deleted outside InterMux)."""
    try:
        entries = os.listdir(config.ETC_NETNS_DIR)
    except OSError:
        return
    existing = set(netns.list_namespaces_matching())
    for name in entries:
        if not re.fullmatch(config.NS_NAME_RE, name) or name in keep or name in existing:
            continue
        path = config.ETC_NETNS_DIR / name
        if path.is_dir() and not path.is_symlink():
            shutil.rmtree(path, ignore_errors=True)


def filter_host_netns(table: Sequence[procs.Proc], pids: Sequence[int], host_netns: Optional[int]) -> List[int]:
    """Keep pids whose network namespace is the host one (drops pids inside InterMux namespaces)."""
    by_pid = {p.pid: p for p in table}
    kept: List[int] = []
    for pid in pids:
        proc = by_pid.get(pid)
        if proc is None:
            continue
        if host_netns is not None and proc.netns is not None and proc.netns != host_netns:
            continue
        kept.append(pid)
    return kept


def adopt(iface: str, app: str, *, user: UserInfo, restore_flag: bool = True, network: Optional[str] = None,
          auto_restore: Optional[bool] = None, reconnect_on_move: Optional[bool] = None) -> Dict[str, Any]:
    """Move the running app's processes into a cgroup whose traffic is routed out of iface. With the user's
    "reconnect on move" setting on (the default), the connections the app already has open are ended so it
    reconnects through iface; with it off they keep their old route until they close."""
    interface = _find_interface(iface)
    if not interface.bindable:
        raise ConflictError(f"interface {iface} cannot be bound (needs an up IPv4 address and a default route)",
                            code="not_bindable")
    # Only the form is checked here: the helper runs as root and must not tell callers which paths exist.
    if not isinstance(app, str) or not app.startswith("/"):
        raise ValidationError(f"application path must be an absolute path: {app}")

    st = state.load_state(config.STATE_FILE)
    # One caller must not exhaust the shared pool of cgroups and routing slots.
    if sum(a.uid == user.uid for a in st.adoptions) >= MAX_ADOPTIONS_PER_USER:
        raise ValidationError("too many adopted apps; release some first")

    handler = apps.get_handler(app)
    found = procs.find_app_procs(app, handler.comm_names(app), uid=user.uid)
    table = procs.list_procs()
    candidates = procs.descendants([p.pid for p in found], table, uid=user.uid) if found else []
    try:
        host_netns: Optional[int] = os.stat("/proc/self/ns/net").st_ino
    except OSError:
        host_netns = None
    pids = filter_host_netns(table, candidates, host_netns)
    if not pids:
        raise NotFoundError(f"no running instances of {app} owned by you", code="not_running")
    already = [pid for pid in pids if adopt_sys.pid_group(pid)]
    pids = [pid for pid in pids if pid not in already]
    if not pids:
        raise ConflictError(f"{os.path.basename(app)} is already routed by InterMux; release it first",
                            code="already_adopted")
    started = {pid: procs.start_time(pid) for pid in pids}

    adopt_id = secrets.token_hex(8)
    slot = adopt_sys.pick_slot({a.slot for a in st.adoptions} | adopt_sys.kernel_slots())
    group = adopt_sys.group_rel(adopt_id)
    gateway = interface.gateways[0] if interface.gateways else None

    # Snapshot scopes before any process moves, including scopes to use for children born afterwards.
    origins: Dict[str, str] = {}
    for pid in pids:
        origin = adopt_sys.read_cgroup_path(pid)
        if origin is not None:
            origins[str(pid)] = origin

    def rollback() -> None:
        # Empty list: release only the real members of the group, never candidates that did not join.
        _safe(adopt_sys.release_group, group, [], origins=origins, uid=user.uid)
        _safe(adopt_sys.delete_nft, slot)
        _safe(adopt_sys.remove_policy, slot)
        if _sync_arp(st):
            _safe(state.save_state, st, config.STATE_FILE)

    moved: List[int] = []
    policy_warnings: List[str] = []
    try:
        adopt_sys.ensure_group(group)
        for pid in pids:
            # Re-check right before the write that this is still the same process of the same user:
            # a pid that exited may have been reused, possibly by another user.
            if _real_uid(pid) != user.uid or procs.start_time(pid) != started[pid]:
                continue
            moved.extend(adopt_sys.move_pids(group, [pid]))
        if moved:
            # Routes and the fwmark rule first, marking last: packets are never marked before a complete
            # table exists for them to follow.
            policy_warnings = adopt_sys.apply_policy(slot, iface, gateway)
            _sync_arp(st, extra_devs=(iface,))
            adopt_sys.apply_nft(slot, group, iface)
    except Exception as exc:
        rollback()
        raise ConflictError(f"could not route {os.path.basename(app)} through {iface}: {exc}",
                            code="adopt_failed") from exc
    if not moved:
        rollback()
        raise NotFoundError("the application exited before it could be routed")

    record = state.Adoption(
        id=adopt_id, iface=iface, app=app, app_name=os.path.basename(app), slot=slot, group=group,
        mark=adopt_sys.slot_mark(slot), table=adopt_sys.slot_table(slot),
        priority=adopt_sys.slot_priority(slot), pids=list(moved), uid=user.uid,
        created_at=datetime.now(timezone.utc).isoformat(timespec="seconds"),
        origins={str(pid): origins[str(pid)] for pid in moved if str(pid) in origins},
        restore=restore_flag, network=network,
    )
    st.adoptions.append(record)
    _remember_route(st, user.uid, iface, app, restore_flag, network, auto_restore, reconnect_on_move)
    reconnect = st.setting(user.uid, "reconnect_on_move")
    reset_warnings = _reset_host_flows(st, list(moved)) if reconnect else []
    try:
        state.save_state(st, config.STATE_FILE)
    except Exception as exc:
        # Without a record nothing would ever release the cgroup, rules and routes: undo them now.
        rollback()
        raise ConflictError(f"could not record the routing of {os.path.basename(app)}: {exc}",
                            code="adopt_failed") from exc
    warnings = ["DNS lookups use the system's normal route"]
    if reconnect:
        warnings += reset_warnings
    else:
        warnings.insert(0, "connections the app already had open keep their old route until they reconnect; "
                           "new connections use " + iface)
    left = [pid for pid in pids if pid not in moved and _real_uid(pid) == user.uid]
    if left:
        warnings.append(f"{len(left)} process(es) of the app could not be moved and keep the old route "
                        f"(pids {', '.join(str(p) for p in left)})")
    if already:
        warnings.append(f"{len(already)} process(es) were already routed by InterMux and were left as they are")
    warnings.extend(policy_warnings)
    return {"adoption": asdict(record), "moved_pids": list(moved), "warnings": warnings}


def _real_uid(pid: int) -> Optional[int]:
    """Real uid of pid from /proc/<pid>/status, or None if it cannot be read."""
    try:
        with open(f"/proc/{pid}/status", "r", encoding="utf-8", errors="replace") as fh:
            for line in fh:
                if line.startswith("Uid:"):
                    return int(line.split()[1])
    except (OSError, ValueError, IndexError):
        return None
    return None


def _release_plumbing(a: state.Adoption, pids: Sequence[int]) -> List[int]:
    """Undo an adoption's cgroup, policy and nft table; each step is attempted even if one fails."""
    released: List[int] = []
    try:
        released = list(adopt_sys.release_group(a.group, pids, origins=a.origins, uid=a.uid))
    except (InterMuxError, OSError) as exc:
        log.warning("release_group %s failed: %s", a.group, exc)
    _safe(adopt_sys.remove_policy, a.slot)
    _safe(adopt_sys.delete_nft, a.slot)
    # The slot's mark can be reused by the next adoption; drop connection entries still carrying it so
    # their replies are not routed into the new adoption's table.
    _safe(adopt_sys.forget_marked_connections, a.slot)
    return released


def release_adoption(adopt_id: str, *, user: Optional[UserInfo] = None) -> Dict[str, Any]:
    """Release one adoption to its owner's original scopes and remove its routing plumbing."""
    st = state.load_state(config.STATE_FILE)
    a = st.find_adoption(adopt_id)
    if a is None:
        raise NotFoundError(f"no adoption with id {adopt_id}")
    if user is not None and user.uid != a.uid:
        raise PermissionDeniedError("this adoption belongs to another user")
    pids = adopt_sys.read_group_pids(a.group)
    if user is not None:
        owned = {p.pid for p in procs.list_procs() if p.uid == user.uid}
        pids = [p for p in pids if p in owned]
    released = _release_plumbing(a, pids)
    remaining = adopt_sys.read_group_pids(a.group)
    if remaining:
        return {"released": released, "still_running": remaining}
    st.adoptions = [x for x in st.adoptions if x.id != adopt_id]
    _sync_arp(st)
    state.save_state(st, config.STATE_FILE)
    return {"released": released, "still_running": []}


def _safe_list(fn: Callable[[], List[str]]) -> List[str]:
    try:
        return list(fn())
    except (InterMuxError, OSError) as exc:
        log.warning("%s failed: %s", getattr(fn, "__name__", "call"), exc)
        return []


def _find_interface(name: str) -> netinfo.Interface:
    for interface in netinfo.list_interfaces():
        if interface.name == name:
            return interface
    raise NotFoundError(f"interface not found: {name}")


def _used_networks(st: state.State) -> List[ipaddress.IPv4Network]:
    cidrs: List[str] = list(st.subnets.values())
    for interface in netinfo.list_interfaces():
        cidrs.extend(interface.ipv4_cidrs)
    # Table 52 is Tailscale's: its rule (priority 5270) is consulted before main, so a subnet route there that
    # covers a namespace subnet would steal the namespace's reply traffic.
    for table in ("main", TAILSCALE_TABLE):
        for route in commands.json_cmd([commands.ip_bin(), "-j", "route", "show", "table", table],
                                       tolerate=("FIB table does not exist",)):
            dst = route.get("dst") if isinstance(route, dict) else None
            if dst and dst != "default":
                cidrs.append(dst)
    return subnets.used_networks(cidrs)


def _binding_pids(st: state.State, b: state.Binding, uid: Optional[int] = None) -> List[int]:
    """Pids that belong to binding b: processes in its namespace (owned by uid when given) that match the app by
    name or path, or descend from the recorded launch pid. If nothing matches and no other binding shares the
    namespace, every process of uid in the namespace counts (scripts whose process name differs from the path)."""
    ino = procs.netns_inode(b.namespace)
    if ino is None:
        return []
    table = procs.list_procs()
    in_ns = {p.pid for p in table if p.netns == ino and (uid is None or p.uid == uid)}
    if not in_ns:
        return []
    comm = apps.get_handler(b.app).comm_names(b.app)
    found = {p.pid for p in procs.find_app_procs(b.app, comm, uid=uid) if p.pid in in_ns}
    if b.pid:
        found |= set(procs.descendants([b.pid], table, uid=uid)) & in_ns
    if not found and not _shares_namespace(st, b):
        found = set(in_ns)
    return sorted(found)


def _shares_namespace(st: state.State, b: state.Binding) -> bool:
    return any(o is not b and o.namespace == b.namespace for o in st.bindings)


def namespace_peers(st: state.State, b: state.Binding,
                    table: Optional[Sequence[procs.Proc]] = None) -> List[state.Binding]:
    """The other apps that still run in b's namespace (a released one included: it uses the namespace's way out)."""
    return [o for o in st.bindings if o is not b and o.namespace == b.namespace and _binding_live(st, o, table)]


def live_move_possible(st: state.State, b: state.Binding, table: Optional[Sequence[procs.Proc]] = None) -> bool:
    """Whether move_app with "adopt" works for b right now: its app runs alone in its namespace, so the
    namespace's way out can be pointed at another interface without touching anything else."""
    return not b.released and not namespace_peers(st, b, table)


def _binding_live(st: state.State, b: state.Binding, table: Optional[Sequence[procs.Proc]] = None) -> bool:
    """Whether b's application still runs. With a recorded pid only that pid's tree counts (a sibling app in the
    same namespace does not keep b alive); without one (old state) any process in the namespace does."""
    if not b.pid:
        return bool(procs.pids_in_netns(b.namespace))
    ino = procs.netns_inode(b.namespace)
    if ino is None:
        return False
    table = procs.list_procs() if table is None else table
    in_ns = {p.pid for p in table if p.netns == ino}
    if not in_ns:
        return False
    if set(procs.descendants([b.pid], table)) & in_ns:
        return True
    return not _shares_namespace(st, b)


def _bound_app_pids(st: state.State, app_path: str, uid: int) -> List[int]:
    """Live pids of uid inside the namespaces of existing bindings of app_path."""
    found: List[int] = []
    for b in st.bindings:
        if b.app == app_path:
            found.extend(_binding_pids(st, b, uid))
    return found


def _teardown_iface(iface: str, cidr: str) -> None:
    _teardown_plumbing(iface, cidr, netns.namespace_name(iface))


def _teardown_binding_plumbing(binding: state.Binding) -> None:
    _teardown_plumbing(binding.iface, binding.subnet, binding.namespace)


def _teardown_plumbing(iface: str, cidr: str, namespace: str) -> None:
    """Remove an interface namespace with its NAT, policy route, firewalld entry and veth.

    Every step is attempted even when an earlier one fails, and the veth always leaves firewalld's
    trusted zone before it is deleted. The first failure is raised at the end."""
    net = ipaddress.IPv4Network(cidr)
    index = subnets.index_of(net)
    host_v, _ = netns.veth_names(iface)
    errors: List[BaseException] = []
    for step, args in ((firewall.remove_nat, (net, iface)),
                       (firewall.remove_masquerades_except, (net, None)),
                       (routing.remove_policy, (net, config.TABLE_BASE + index, config.PRIORITY_BASE + index)),
                       (firewall.untrust_veth, (host_v,)),
                       (netns.delete_veth, (host_v,)),
                       (netns.delete_namespace, (namespace,)),
                       (_remove_tmpdirs, (namespace,))):
        try:
            step(*args)
        except (InterMuxError, OSError) as exc:
            log.warning("%s failed while removing %s: %s", getattr(step, "__name__", step), iface, exc)
            errors.append(exc)
    if errors:
        raise errors[0]


def _remove_tmpdirs(namespace: str) -> None:
    """Delete the per-user TMPDIRs of a namespace that is gone (/tmp/intermux-<namespace>-<uid>).

    Only real directories named for that namespace and owned by the uid in their name are removed;
    shutil.rmtree does not follow symlinks inside them."""
    prefix = f"intermux-{namespace}-"
    try:
        entries = os.listdir("/tmp")
    except OSError:
        return
    for entry in entries:
        uid_text = entry[len(prefix):] if entry.startswith(prefix) else ""
        if not uid_text.isdigit():
            continue
        path = os.path.join("/tmp", entry)
        try:
            info = os.lstat(path)
        except OSError:
            continue
        if stat.S_ISDIR(info.st_mode) and info.st_uid == int(uid_text):
            shutil.rmtree(path, ignore_errors=True)


def _remove_rule(rule: Dict[str, Any]) -> None:
    net = ipaddress.IPv4Network(f"{rule['src']}/{rule.get('srclen', 32)}", strict=False)
    routing.remove_policy(net, int(rule["table"]), int(rule["priority"]))


def _safe(fn: Callable[..., Any], *args: Any, **kwargs: Any) -> bool:
    try:
        fn(*args, **kwargs)
        return True
    except (InterMuxError, OSError, KeyError, TypeError, ValueError) as exc:
        log.warning("%s%s failed: %s", fn.__name__, args, exc)
        return False


def _unique(items: Sequence[Any]) -> List[Any]:
    seen: Dict[Any, None] = {}
    for item in items:
        seen.setdefault(item, None)
    return list(seen)


def _ensure_tmpdir(user: UserInfo, namespace: str) -> None:
    """Create the per-namespace TMPDIR, or verify an existing one is a real directory owned by the user."""
    path = tmpdir_path(namespace, user.uid)
    created = False
    try:
        os.mkdir(path, 0o700)
        created = True
    except FileExistsError:
        pass
    # O_NOFOLLOW makes a pre-planted symlink fail to open; the fstat checks below cover the rest.
    try:
        fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    except OSError as exc:
        raise ConflictError(f"unsafe TMPDIR: {path}", code="unsafe_path") from exc
    try:
        st = os.fstat(fd)
        if not stat.S_ISDIR(st.st_mode):
            raise ConflictError(f"unsafe TMPDIR: {path}", code="unsafe_path")
        if created:
            os.fchown(fd, user.uid, user.gid)
        elif st.st_uid != user.uid:
            raise ConflictError(f"TMPDIR {path} is not owned by {user.username}", code="unsafe_path")
    finally:
        os.close(fd)


def _open_log(user: UserInfo, filename: str) -> Tuple[int, str]:
    """Open the app log under the user's home without following symlinks; returns (fd, path)."""
    rel = config.APP_LOG_DIR_REL
    home = Path(user.home)
    dirfd = os.open(str(home), os.O_RDONLY | os.O_DIRECTORY)
    try:
        parts = rel.parts
        for i, part in enumerate(parts):
            next_fd = _open_dir_at(dirfd, part, user.uid, user.gid, 0o700 if i == len(parts) - 1 else 0o755)
            os.close(dirfd)
            dirfd = next_fd
        fd, created = _open_log_file(dirfd, filename)
    finally:
        os.close(dirfd)
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode) or st.st_nlink != 1:
            raise ConflictError(f"refusing unsafe log file: {filename}", code="unsafe_path")
        if not created and st.st_uid != user.uid:
            raise ConflictError(f"refusing log file not owned by {user.username}: {filename}",
                                code="unsafe_path")
        os.fchown(fd, user.uid, user.gid)
    except BaseException:
        os.close(fd)
        raise
    return fd, str(home / rel / filename)


def _open_log_file(dirfd: int, filename: str) -> Tuple[int, bool]:
    """Open or create the log file relative to dirfd without following symlinks; returns (fd, created)."""
    # O_NONBLOCK keeps a planted FIFO from blocking the open; it is cleared once the file is verified regular.
    flags = os.O_WRONLY | os.O_APPEND | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_NOCTTY
    created = False
    try:
        fd = os.open(filename, flags | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=dirfd)
        created = True
    except FileExistsError:
        try:
            fd = os.open(filename, flags, dir_fd=dirfd)
        except OSError as exc:
            raise ConflictError(f"refusing unsafe log file: {filename}", code="unsafe_path") from exc
    except OSError as exc:
        raise ConflictError(f"refusing unsafe log file: {filename}", code="unsafe_path") from exc
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode) or st.st_nlink != 1:
            raise ConflictError(f"refusing unsafe log file: {filename}", code="unsafe_path")
        fcntl.fcntl(fd, fcntl.F_SETFL, fcntl.fcntl(fd, fcntl.F_GETFL) & ~os.O_NONBLOCK)
    except BaseException:
        os.close(fd)
        raise
    return fd, created


def _open_dir_at(parent_fd: int, name: str, uid: int, gid: int, mode: int) -> int:
    """Open (creating if needed) a directory relative to parent_fd; refuses symlinks and non-directories."""
    created = False
    try:
        os.mkdir(name, mode, dir_fd=parent_fd)
        created = True
    except FileExistsError:
        pass
    try:
        fd = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent_fd)
    except OSError as exc:
        raise ConflictError(f"refusing unsafe path component: {name}", code="launch_failed") from exc
    if created:
        os.fchown(fd, uid, gid)
    return fd


# ---------------------------------------------------------------------------
# Saved routes: take an app off its route, put it back, follow its network
# ---------------------------------------------------------------------------

REMOVED_WAIT = 2.0


def _remember_route(st: state.State, uid: int, iface: str, app: str, restore_flag: bool,
                    network: Optional[str], auto_restore: Optional[bool],
                    reconnect_on_move: Optional[bool] = None) -> None:
    """Keep what the watcher needs about the route a user just made: its restore flag and network, and
    the user's auto_restore and reconnect_on_move settings. Everything here came from the user: it was
    validated by the helper."""
    st.upsert_saved_route(uid, iface, app, restore_flag, network)
    for key, value in (("auto_restore", auto_restore), ("reconnect_on_move", reconnect_on_move)):
        if value is not None:
            st.user_settings.setdefault(str(uid), {})[key] = value


def _refuse_released_lane(st: state.State, iface: str) -> None:
    """A lane whose namespace still holds an app that was taken off its route cannot take a new route: the
    namespace is that app's way to the default network. The caller closes the app or undoes the removal."""
    for b in st.bindings_for_iface(iface):
        if b.released and _binding_live(st, b):
            raise ConflictError(f"{b.app_name} was taken off {iface} but is still running there; close it "
                                "or undo the removal first", code="released_running", data={"app": b.app})


def _drop_dead_moved(st: state.State, iface: str, app: str) -> None:
    """Forget bindings of apps that were moved here (or off this lane's namespace) and have since exited: a new
    route on the lane starts from a clean namespace way out, and the moved route is made again by this bind."""
    st.bindings = [b for b in st.bindings
                   if not (b.moved_to and (b.iface == iface or (b.moved_to == iface and b.app == app))
                           and not _binding_live(st, b))]


def _refuse_moved_lane(st: state.State, iface: str, app: str) -> None:
    """A new route on a lane cannot share the namespace of an app that was moved off it without a restart: the
    namespace leaves through the interface the app was moved to. The app that was moved onto the lane counts as
    already routed there."""
    for b in st.bindings:
        if not b.moved_to or b.released or not _binding_live(st, b):
            continue
        if b.iface == iface:
            raise ConflictError(f"{b.app_name} was moved from {iface} to {b.moved_to} and still runs in its "
                                f"network; move it back or close it first", code="moved_running",
                                data={"app": b.app})
        if b.moved_to == iface and b.app == app:
            raise ConflictError(f"{b.app_name} is already routed through {iface}", code="already_adopted")


def _lane_route(st: state.State, iface: str,
                current: Optional[Dict[str, netinfo.Interface]] = None) -> Optional[Tuple[str, Optional[str]]]:
    """(device, gateway) that the namespace of iface should leave through now; None to block it."""
    target = st.egress.get(iface)
    if target == "":
        return None
    if target == state.DEFAULT_EGRESS:
        way = routing.main_default()
        if way is None:
            return None
        found = (current or {}).get(way["dev"])
        gateway = way["gateway"] or (found.gateways[0] if found is not None and found.gateways else None)
        return way["dev"], gateway
    dev = target or iface
    if current is None:
        current = {i.name: i for i in netinfo.list_interfaces()}
    found = current.get(dev)
    if found is None or not found.bindable:
        return None
    return dev, (found.gateways[0] if found.gateways else None)


def _apply_lane(st: state.State, iface: str, current: Optional[Dict[str, netinfo.Interface]] = None) -> None:
    """Make the namespace of iface leave the way st.egress says, new connections at once: the new default
    route replaces the old one in place, so the table is never empty. A way with no usable route blocks."""
    cidr = st.subnets.get(iface)
    if cidr is None:
        return
    net = ipaddress.IPv4Network(cidr)
    index = subnets.index_of(net)
    table = config.TABLE_BASE + index
    priority = config.PRIORITY_BASE + index
    host_v = netns.veth_names(iface)[0]
    way = _lane_route(st, iface, current)
    if way is None:
        routing.pause_policy(net, table, priority, host_v)
        return
    dev, gateway = way
    firewall.ensure_nat(net, dev)
    routing.ensure_policy(net, dev, table, priority, gateway, host_v)
    firewall.remove_masquerades_except(net, dev)
    # Name servers of the old network may not answer here: put the new way's own router first.
    if iface not in st.dns:
        _safe(_write_lane_dns, iface, net, [g for g in [gateway] if g] + list(PUBLIC_DNS))


def _write_lane_dns(iface: str, net: ipaddress.IPv4Network, servers: List[str]) -> None:
    ns = netns.namespace_name(iface)
    netns.write_resolv_conf(ns, list(dict.fromkeys(servers)))
    netns.ensure_dns_redirect(ns, list(dict.fromkeys(servers)), netns.veth_names(iface)[1],
                              str(subnets.ns_ip(net)), firewall.iptables_cmd())


# ---------------------------------------------------------------------------
# Open connections when a route moves ("Reconnect open connections when moving an app")
# ---------------------------------------------------------------------------

def _reconnect_wanted(st: state.State, uids: Sequence[Optional[int]]) -> bool:
    """Whether one of these users keeps "reconnect open connections when moving an app" on (the default)."""
    return any(st.setting(uid if uid is not None else -1, "reconnect_on_move") for uid in uids)


def _reset_done(st: state.State, key: str, result: flows.ResetResult) -> List[str]:
    if result.flows:
        st.flow_resets[key] = time.time() + flows.WINDOW + 5
        log.info("reset %d open connection(s) (%s)", result.flows, key)
    return list(result.warnings)


def _reset_host_flows(st: state.State, pids: Sequence[int]) -> List[str]:
    """End the open connections of an adopted app (its pids) so it reconnects on the route it has now. Never
    raises: a failed reset is a warning, the move itself has worked."""
    if not pids:
        return []
    try:
        return _reset_done(st, state.RESET_HOST_KEY, flows.reset_host_flows(pids))
    except (InterMuxError, OSError) as exc:
        log.warning("cannot reset open connections: %s", getattr(exc, "message", exc))
        return ["connections the app already had open could not be reset; they may keep their old route "
                "until they reconnect"]


def _reset_namespace_flows(st: state.State, ns: str) -> List[str]:
    """End the open connections inside a namespace app's network (see _reset_host_flows)."""
    try:
        return _reset_done(st, f"ns:{ns}", flows.reset_namespace_flows(ns))
    except (InterMuxError, OSError) as exc:
        log.warning("cannot reset open connections in %s: %s", ns, getattr(exc, "message", exc))
        return ["connections the app already had open could not be reset; they may keep their old route "
                "until they reconnect"]


def _reset_adoption(st: state.State, a: state.Adoption, pids: Optional[Sequence[int]] = None) -> List[str]:
    """Reset an adopted app's connections when its owner wants that. `pids` when the group is already gone."""
    if not _reconnect_wanted(st, [a.uid]):
        return []
    return _reset_host_flows(st, adopt_sys.read_group_pids(a.group) if pids is None else pids)


def _reset_lane(st: state.State, bindings: Sequence[state.Binding]) -> List[str]:
    """Reset the connections of the app(s) in a lane's namespace when an owner wants that."""
    if not bindings or not _reconnect_wanted(st, [b.uid for b in bindings]):
        return []
    return _reset_namespace_flows(st, bindings[0].namespace)


def _expire_flow_resets(st: state.State, now: Optional[float] = None) -> bool:
    """Delete the reject tables whose window has ended. True when the state changed."""
    now = time.time() if now is None else now
    changed = False
    for key, until in list(st.flow_resets.items()):
        if until > now:
            continue
        if key == state.RESET_HOST_KEY:
            _safe(flows.drop_window, None)
        elif netns.namespace_exists(key[len("ns:"):]):
            _safe(flows.drop_window, key[len("ns:"):])
        del st.flow_resets[key]
        changed = True
    return changed


def _drop_saved(st: state.State, uid: int, iface: str, app: str) -> None:
    st.saved_routes = [r for r in st.saved_routes if not (r.uid == uid and r.iface == iface and r.app == app)]


def _release_binding(st: state.State, binding: state.Binding) -> str:
    """Take one namespace binding off its route without closing the app. Returns "released" when the app
    keeps running through the default network, "dropped" when nothing was running."""
    if not _binding_live(st, binding):
        st.bindings = [b for b in st.bindings if b is not binding]
        cidr = st.subnets.get(binding.iface)
        if cidr is not None and not st.bindings_for_iface(binding.iface) \
                and not procs.pids_in_netns(binding.namespace):
            _safe(_teardown_iface, binding.iface, cidr)
            st.forget_iface(binding.iface)
        return "dropped"
    sharing = [b for b in st.bindings_for_iface(binding.iface)
               if b is not binding and not b.released and _binding_live(st, b)]
    if sharing:
        raise ConflictError(f"{binding.app_name} shares this network with {', '.join(b.app_name for b in sharing)}; "
                            "an app inside InterMux's network cannot leave it alone. Remove those routes too, "
                            "or close them first", code="shared_route",
                            data={"apps": [b.app for b in sharing]})
    binding.released = True
    st.egress[binding.iface] = state.DEFAULT_EGRESS
    _apply_lane(st, binding.iface)
    _reset_lane(st, [binding])
    return "released"


def remove_route(iface: str, app: str, *, user: UserInfo) -> Dict[str, Any]:
    """Take app off its route on iface without closing it: its new connections use the default network at once.

    An app routed while running (an adoption) is returned to its own cgroup. An app started inside the
    interface's namespace stays there, and the namespace is pointed at the system's default route. The
    saved route in root's record goes too, so route_on_start does not catch the app again."""
    st = state.load_state(config.STATE_FILE)
    outcome: List[str] = []
    for a in [a for a in st.adoptions if a.iface == iface and a.app == app]:
        if a.uid != user.uid:
            continue
        owned = {p.pid for p in procs.list_procs() if p.uid == user.uid}
        members = [p for p in adopt_sys.read_group_pids(a.group) if p in owned]
        _release_plumbing(a, members)
        if adopt_sys.read_group_pids(a.group):
            outcome.append("still_running")
        else:
            st.adoptions = [x for x in st.adoptions if x.id != a.id]
            outcome.append("released")
        _reset_adoption(st, a, members)
    binding = st.find_binding(iface, app)
    if binding is not None:
        _check_binding_owner(binding, user.uid)
        if not binding.released:
            outcome.append(_release_binding(st, binding))
    _drop_saved(st, user.uid, iface, app)
    _sync_arp(st)
    state.save_state(st, config.STATE_FILE)
    return {"iface": iface, "app": app, "outcome": outcome}


def restore_route(iface: str, app: str, *, user: UserInfo, restore_flag: bool = True,
                  network: Optional[str] = None) -> Dict[str, Any]:
    """Put a removed route back. An app that was taken off its namespace route goes back onto it without a
    restart; an app that runs outside InterMux is moved onto iface (adopt). NotFoundError(not_running) when
    the app is not running: its saved route simply waits."""
    st = state.load_state(config.STATE_FILE)
    binding = st.find_binding(iface, app)
    if binding is not None and binding.released:
        _check_binding_owner(binding, user.uid)
        if not _binding_live(st, binding):
            raise NotFoundError(f"{binding.app_name} is not running", code="not_running")
        if not _find_interface(iface).bindable:
            raise ConflictError(f"interface {iface} cannot be bound (needs an up IPv4 address and a default route)",
                                code="not_bindable")
        binding.released = False
        if binding.moved_to:
            st.egress[binding.iface] = binding.moved_to      # back on the lane it was moved to
        else:
            st.egress.pop(binding.iface, None)
        _apply_lane(st, binding.iface)
        _sync_arp(st)
        _reset_lane(st, [binding])
        _remember_route(st, user.uid, iface, app, binding.restore, binding.network, None)
        state.save_state(st, config.STATE_FILE)
        return {"restored": "namespace"}
    return dict(adopt(iface, app, user=user, restore_flag=restore_flag, network=network), restored="adopted")


def set_route_options(*, user: UserInfo, auto_restore: Optional[bool] = None, route_on_start: Optional[bool] = None,
                      reconnect_on_move: Optional[bool] = None,
                      routes: Optional[List[Dict[str, Any]]] = None) -> Dict[str, Any]:
    """Store the user's route settings, and, when `routes` is given, replace the user's list of saved routes
    (what route_on_start matches) and update the flags of the routes that are live."""
    st = state.load_state(config.STATE_FILE)
    mine = st.user_settings.setdefault(str(user.uid), {})
    for key, value in (("auto_restore", auto_restore), ("route_on_start", route_on_start),
                       ("reconnect_on_move", reconnect_on_move)):
        if value is not None:
            mine[key] = value
    if routes is not None:
        st.saved_routes = [r for r in st.saved_routes if r.uid != user.uid]
        for item in routes:
            st.upsert_saved_route(user.uid, item["iface"], item["app"], item["restore"], item["network"])
            for b in st.bindings:
                if b.lane == item["iface"] and b.app == item["app"] and b.uid == user.uid:
                    b.restore, b.network = item["restore"], item["network"]
            for a in st.adoptions:
                if a.iface == item["iface"] and a.app == item["app"] and a.uid == user.uid:
                    a.restore, a.network = item["restore"], item["network"]
    state.save_state(st, config.STATE_FILE)
    return {"settings": {key: st.setting(user.uid, key) for key in state.USER_SETTING_KEYS},
            "routes": sum(1 for r in st.saved_routes if r.uid == user.uid)}


def _links_now(need_ssids: bool = True) -> Tuple[Dict[str, restore.Link], Dict[str, netinfo.Interface]]:
    interfaces = netinfo.list_interfaces()
    return (restore.links_from(interfaces, wifi.ssids() if need_ssids else {}),
            {i.name: i for i in interfaces})


def _adoption_apply(a: state.Adoption, dev: str, current: Dict[str, netinfo.Interface]) -> None:
    interface = current.get(dev)
    gateway = interface.gateways[0] if interface is not None and interface.gateways else None
    adopt_sys.apply_policy(a.slot, dev, gateway)
    adopt_sys.apply_nft(a.slot, a.group, dev)


def restore_pass(*, gone: Optional[Dict[Any, float]] = None, now: Optional[float] = None,
                 only_iface: Optional[str] = None, uid: Optional[int] = None, immediate: bool = False,
                 links: Optional[Dict[str, restore.Link]] = None,
                 current: Optional[Dict[str, netinfo.Interface]] = None) -> Dict[str, Any]:
    """Look at every live route and do what its network now needs (see restore.plan_lane):

    - back on its interface, or on another interface of the same network: put it there, note "restored";
    - network away, restoring wanted: keep it blocked, note "paused";
    - network away, restoring not wanted: take it off its route (it uses the default network), note "removed".

    `gone` carries first-seen times between passes. With `immediate` nothing waits for the grace time, and
    only putting routes back is done (that is "Restore now"). Callers hold the state lock."""
    st = state.load_state(config.STATE_FILE)
    if not st.bindings and not st.adoptions:
        return {}
    now = time.monotonic() if now is None else now
    gone = {} if gone is None else gone
    lanes: Dict[str, List[state.Binding]] = {}
    for b in st.bindings:
        if not b.released and only_iface in (None, b.lane) and (uid is None or b.uid == uid):
            lanes.setdefault(b.iface, []).append(b)
    watched = [a for a in st.adoptions if only_iface in (None, a.iface) and (uid is None or a.uid == uid)]
    if not lanes and not watched:
        return {}
    if links is None or current is None:
        try:
            links, current = _links_now(any(b.network for bs in lanes.values() for b in bs)
                                        or any(a.network for a in watched))
        except (InterMuxError, OSError) as exc:
            log.warning("cannot list interfaces: %s", exc)
            return {}
    report: Dict[str, List[str]] = {"restored": [], "paused": [], "removed": []}
    changed = False

    def note(kind: str, owner: Optional[int], lane: str, app: str, name: str, network: Optional[str]) -> None:
        if owner is not None:
            st.add_event(owner, kind, lane, app, name, network)
        report[kind].append(name)

    for iface, bs in sorted(lanes.items()):
        # iface is the lane of the namespace; an app that was moved without a restart is on another lane (home)
        # and its namespace leaves through that lane's interface while all is well.
        home = next((b.moved_to for b in bs if b.moved_to), iface)
        usual = None if home == iface else home
        network = next((b.network for b in bs if b.network), None)
        wanted = any(b.restore and st.setting(b.uid if b.uid is not None else -1, "auto_restore") for b in bs)
        cur_egress = st.egress.get(iface)
        plan = restore.plan_lane(iface=home, network=network, links=links, restore=wanted, auto_restore=True,
                                 egress=cur_egress if cur_egress not in (None, "", state.DEFAULT_EGRESS, home) else None)
        first = restore.track(gone, ("ns", iface), plan, now)
        if immediate:
            if plan.kind not in (restore.ACTIVE, restore.RETARGET):
                continue
        elif not restore.settled(plan, first, now):
            continue
        cur = st.egress.get(iface)
        if plan.kind == restore.ACTIVE and cur != state.DEFAULT_EGRESS and cur != usual:
            if usual is None:
                st.egress.pop(iface)
            else:
                st.egress[iface] = usual
            _apply_lane(st, iface, current)
            _reset_lane(st, bs)
            for b in bs:
                note("restored", b.uid, home, b.app, b.app_name, b.network)
            changed = True
        elif plan.kind == restore.RETARGET and cur != plan.dev:
            st.egress[iface] = plan.dev or ""
            _apply_lane(st, iface, current)
            _reset_lane(st, bs)
            for b in bs:
                note("restored", b.uid, home, b.app, b.app_name, b.network)
            changed = True
        elif plan.kind == restore.PAUSED and cur != "":
            st.egress[iface] = ""
            _apply_lane(st, iface, current)
            _reset_lane(st, bs)
            for b in bs:
                note("paused", b.uid, home, b.app, b.app_name, b.network)
            changed = True
        elif plan.kind == restore.REMOVE:
            st.egress[iface] = state.DEFAULT_EGRESS
            for b in bs:
                b.released = True
                _drop_saved(st, b.uid if b.uid is not None else -1, home, b.app)
                note("removed", b.uid, home, b.app, b.app_name, b.network)
            _apply_lane(st, iface, current)
            _reset_lane(st, bs)
            changed = True

    for a in watched:
        plan = restore.plan_lane(iface=a.iface, network=a.network, links=links, restore=a.restore,
                                 auto_restore=st.setting(a.uid, "auto_restore"), egress=a.egress)
        first = restore.track(gone, ("ad", a.id), plan, now)
        if immediate:
            if plan.kind not in (restore.ACTIVE, restore.RETARGET):
                continue
        elif not restore.settled(plan, first, now):
            continue
        try:
            if plan.kind in (restore.ACTIVE, restore.RETARGET):
                dev = plan.dev or a.iface
                new_egress = None if dev == a.iface else dev
                if a.paused or a.egress != new_egress:
                    a.paused, a.egress = False, new_egress
                    _adoption_apply(a, dev, current)
                    _reset_adoption(st, a)
                    note("restored", a.uid, a.iface, a.app, a.app_name, a.network)
                    changed = True
            elif plan.kind == restore.PAUSED and not a.paused:
                adopt_sys.pause_policy(a.slot)
                a.paused = True
                _reset_adoption(st, a)
                note("paused", a.uid, a.iface, a.app, a.app_name, a.network)
                changed = True
            elif plan.kind == restore.REMOVE:
                members = adopt_sys.read_group_pids(a.group)
                _release_plumbing(a, members)
                if not adopt_sys.read_group_pids(a.group):
                    st.adoptions = [x for x in st.adoptions if x.id != a.id]
                _reset_adoption(st, a, members)
                _drop_saved(st, a.uid, a.iface, a.app)
                note("removed", a.uid, a.iface, a.app, a.app_name, a.network)
                changed = True
        except (InterMuxError, OSError) as exc:
            log.warning("restore pass for adoption %s failed: %s", a.id, exc)
    if (changed or st.arp_prev) and _sync_arp(st, current=current):
        changed = True
    if changed:
        state.save_state(st, config.STATE_FILE)
    return {key: value for key, value in report.items() if value}


def _sync_arp(st: state.State, *, current: Optional[Dict[str, netinfo.Interface]] = None,
              extra_devs: Sequence[str] = ()) -> bool:
    """Keep per-card arp_ignore and arp_announce in step with active routes on shared subnets. Never raises."""
    routed = arp.routed_devices(st, extra=extra_devs)
    if not routed and not st.arp_prev:
        return False
    if routed:
        if current is None:
            try:
                interfaces = netinfo.list_interfaces()
            except (InterMuxError, OSError) as exc:
                log.warning("cannot list interfaces for ARP isolation: %s", exc)
                return False
        else:
            interfaces = list(current.values())
        wanted = arp.shared_subnet_ifaces(routed, interfaces)
    else:
        interfaces = list(current.values()) if current is not None else []
        wanted = set()
    try:
        return arp.sync(
            st.arp_prev,
            wanted,
            interfaces,
            before_write=lambda: state.save_state(st, config.STATE_FILE),
        )
    except Exception as exc:  # noqa: BLE001 - ARP tuning must never break routing
        log.warning("cannot update ARP settings: %s", exc)
        return False


def restore_now(iface: str, *, user: UserInfo) -> Dict[str, Any]:
    """Re-apply the waiting routes of this user on one lane now. Returns {"restored": [names]}."""
    report = restore_pass(only_iface=iface, uid=user.uid, immediate=True)
    return {"restored": report.get("restored", [])}


def route_new_processes(new: Sequence[restore.NewProc], *, links: Optional[Dict[str, restore.Link]] = None
                        ) -> Dict[str, Any]:
    """Route processes that just started and match a saved route of a user who turned route_on_start on. They
    are moved with adopt(), as if the user had used Move without restarting. Callers hold the state lock."""
    st = state.load_state(config.STATE_FILE)
    settings = {int(uid): bool(item.get("route_on_start")) for uid, item in st.user_settings.items() if uid.isdigit()}
    if not new or not st.saved_routes or not any(settings.values()):
        return {}
    if links is None:
        try:
            links, _current = _links_now(any(r.network for r in st.saved_routes))
        except (InterMuxError, OSError) as exc:
            log.warning("cannot list interfaces: %s", exc)
            return {}
    targets = restore.start_targets(new, st.saved_routes, settings, links,
                                    lambda app: apps.get_handler(app).comm_names(app), os.path.realpath)
    routed: List[str] = []
    for uid_, iface, app in targets:
        route = next(r for r in st.saved_routes if r.uid == uid_ and r.iface == iface and r.app == app)
        try:
            adopt(iface, app, user=session_user(uid_), restore_flag=route.restore, network=route.network)
            routed.append(os.path.basename(app))
        except InterMuxError as exc:
            if exc.code not in ("already_adopted", "not_running"):
                log.warning("could not route %s on start: %s", app, exc.message)
    return {"routed_on_start": routed} if routed else {}


def session_user(uid: int) -> UserInfo:
    from intermux.system import session
    return session.user_for_uid(uid)
