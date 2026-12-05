# InterMux for Windows, v3: plan

Status: in progress. Language rule: the engine's data plane stays Go because it is built on gVisor; all other new code is Rust inside InterMux.exe (window, bridge, setup, uninstall). The base is the base commit on `feat/windows-v3`, which imports the Go engine from `feat/windows-2.2.1` and removes the old SOCKS proxy edition.

## 1. Goal

One file, `InterMux.exe`. The user downloads it, double-clicks it, approves one administrator prompt the first time, picks an app and a network adapter, and the app's traffic leaves through that adapter. It should feel like the Linux edition. It uses the same Rune window, the same Bindings table and the same New binding form.

What it must do:

- Route TCP, UDP and DNS for the chosen app out of the chosen adapter. This includes apps that ignore proxy settings.
- Run the bound app as the normal user, never as administrator.
- Leave the PC's network untouched when nothing is bound.
- Survive crashes. If the engine dies, Windows gets its normal routes back.
- Ask for administrator once (setup), not on every launch.

## 2. Why the current Windows builds have no internet

### 2.1 `main` before v3: the SOCKS proxy edition (`windows/` in Python)

- It starts a SOCKS5 proxy and binds its outgoing socket to the adapter's IP address. Windows picks the outgoing adapter by destination route, not by source address. So the traffic still leaves through the default adapter, now carrying another adapter's source IP, and the router drops it. The app shows "no internet".
- Most Windows apps ignore `ALL_PROXY`. A browser that is already running ignores `--proxy-server` too.

### 2.2 `feat/windows-2.2.1`: the Go engine with Wintun and gVisor

The design is right: a Wintun virtual adapter takes the traffic, the userspace gVisor network stack ends each connection, and the engine opens a new connection pinned to the chosen adapter. Several bugs break it:

| # | Problem | Effect |
|---|---------|--------|
| 1 | The packet loop that feeds gVisor (`tun2socks iobased` dispatch loop) stops for good on the first read error from Wintun, and nothing restarts it. | Every app on the PC loses internet while the adapter still shows as up. |
| 2 | tun2socks finishes the app's TCP handshake before the engine dials the real server. | A failed dial looks like a dropped connection, not a refused one. On IPv6 the app thinks it connected and never falls back to IPv4. |
| 3 | Outgoing sockets are pinned with `IP_UNICAST_IF` but not bound to the adapter's address. | Unreliable egress on some adapters and VPNs. |
| 4 | The owning-process lookup gives up after about 0.6 ms and reads the table that includes listeners. | The first connection of a bound app often misses its rule and goes out the default adapter. |
| 5 | The two `/1` routes send everything into Wintun, including LAN, link-local and multicast traffic. | LAN devices, printers and host-only VM networks break, and every LAN packet goes through the engine. |
| 6 | Wintun comes up when the engine starts, even with nothing bound. | The whole PC depends on the engine all the time. |
| 7 | A VPN adapter without a default route (`/0`) can't be dialed through. | Binding to such a VPN fails with "network unreachable". |
| 8 | IPv6 is captured even when the chosen adapter has no IPv6. | Dual-stack sites hang. |
| 9 | The app is started before its binding is registered. | The first packets escape the binding. |
| 10 | The engine must already sit in `C:\Program Files\InterMux`, but nothing installs it there. | Running the downloaded exe fails before routing starts. |
| 11 | The Windows CI never sends real traffic through Wintun. Its "public IP" check is a loopback stub. | All of the above passed CI. |

## 3. How the reference tools do it

Four open-source Windows tools were studied. The approach that works reliably is the one this plan follows:

- A Wintun adapter takes internet-bound traffic through routes that cover the public address space but skip private, link-local, multicast and broadcast ranges.
- A userspace stack (gVisor) ends each connection. The engine looks up the owning process from the Windows connection tables and opens a real Winsock socket. The socket is bound to the chosen adapter's address and pinned with `IP_UNICAST_IF` (network byte order for IPv4) or `IPV6_UNICAST_IF`.
- It dials first and only then accepts the app's connection. If the dial fails, the app gets a reset straight away.
- It waits for the owning process: up to 50 ms normally, 250 ms under load. For UDP it queues a few packets while it waits.
- It adds a high-metric default route (metric 4096) on a VPN adapter that has none, so the pinned socket can reach the internet.
- It refuses IPv6 when the chosen adapter has no IPv6, so apps fall back to IPv4 at once.
- It runs as a LocalSystem service. The service's permissions let the signed-in user start it, so there's no administrator prompt after setup.
- It journals every change it makes to Windows (routes, adapter, firewall filters) and undoes them after a crash.

The packet-rewriting alternative (WinDivert) was rejected. Packets reinjected outbound go out by the routing table, not by the interface index you ask for. A WinDivert fork documents this failure. Defender also flags WinDivert as a hacktool, while `wintun.dll` is signed by WireGuard LLC.

The InterMux code is written fresh. No code is copied from these projects.

## 4. Architecture

```
InterMux.exe  (Rust, runs as the user)
 ├─ the Rune window
 ├─ child: InterMux.exe --bridge   (Rust; NDJSON over stdio, same protocol as intermux/gui_bridge.py)
 │           ├─ starts the apps as the user (created suspended, registered, then resumed)
 │           └─ talks to the service over the named pipe
 ├─ embedded: intermux-net.exe (Go engine) and wintun.dll, written only by setup
 └─ once: InterMux.exe --setup (elevated by UAC) installs the files and the service
          InterMux.exe --uninstall (from Apps & features) removes everything

InterMuxEngine service (C:\Program Files\InterMux\intermux-net.exe service run, LocalSystem, Go)
 ├─ Wintun adapter "InterMux", up only while at least one binding exists
 ├─ gVisor stack, owning-process lookup, per-binding rules, DNS, speed limits, counters
 └─ named pipe \\.\pipe\InterMux\engine: SYSTEM and Administrators full; Authenticated Users
    read/write data only (no new pipe instances); every request is checked against the caller's SID
```

### 4.1 First run and setup

1. The user double-clicks `InterMux.exe`. The Rune window opens straight away.
2. The window checks for `C:\Program Files\InterMux\intermux-net.exe`, the `InterMuxEngine` service, and that the installed engine's version matches the one embedded in `InterMux.exe`. Nothing is unpacked into the user's folders, so no exe ever runs from a user-writable directory.
3. If any check fails, the window shows one screen with one button: **Set up InterMux** (administrator, one time).
4. The button runs `InterMux.exe --setup` through UAC (`ShellExecuteExW`, verb `runas`) and waits for it.
5. The elevated `InterMux.exe --setup` then:
   - copies itself to `C:\Program Files\InterMux\InterMux.exe`;
   - writes the embedded engine there;
   - writes `wintun.dll` there, creates or updates the service with a start permission for Authenticated Users, starts it, and adds a Start menu shortcut and an "Apps & features" entry.
6. The window then starts `InterMux.exe --bridge` as the user, with `INTERMUX_LAUNCHER` set. Later launches need no prompt, and the bridge starts the service if it's stopped.
7. When a newer `InterMux.exe` carries a newer engine, step 2 fails on the version check and the window asks for setup again. That's one prompt per upgrade. The bridge's `setup_engine` op does the same UAC step from inside a running session.

Uninstall goes through "Apps & features" and runs `InterMux.exe --uninstall`. It stops and deletes the service, restores routes, removes the Wintun adapter and the files, and removes the shortcut.

### 4.2 Starting a bound app

1. The bridge creates the app's process suspended, running as the user.
2. It registers the PID, the exe path and the chosen adapter with the service.
3. It resumes the process. The app's first packet already has its rule.

Child processes are covered by following parent PIDs in the process snapshot. Browsers get a separate profile per adapter, as on Linux. Already running apps use `adopt`, the same as "Shift current session" on Linux.

## 5. Engine data plane changes (`windows/engine`)

1. **Capture routes.** Replace the two `/1` routes with routes that cover all public IPv4 and IPv6 space. Leave out `10/8`, `172.16/12`, `192.168/16`, `169.254/16`, `100.64/10`, `224/4`, `255.255.255.255/32`, `fc00::/7`, `fe80::/10` and `ff00::/8`. Use metric 0, and turn off router discovery and DNS registration on the adapter.
2. **Lazy Wintun.** Create the adapter and routes when the first binding is registered. Remove them when the last binding goes. With no bindings, the PC's network is untouched.
3. **Own TCP forwarder on gVisor**, replacing the tun2socks `core` package. For each SYN: find the owner, choose the adapter, dial, and only then complete the handshake. If the dial fails, send a reset. Also support half-close, keepalive and `TCP_NODELAY`.
4. **UDP.** NAT keyed on the app's source address and port, with an idle timeout of 60 to 120 s. Queue up to 64 packets while the owner lookup runs. Turn off `SIO_UDP_CONNRESET`.
5. **Outgoing sockets.** Bind to the chosen adapter's own address, then pin with `IP_UNICAST_IF` / `IPV6_UNICAST_IF`. If pinning fails, the connection fails. It never falls back to the default route.
6. **Owner lookup.** Use `TCP_TABLE_OWNER_PID_CONNECTIONS`. For UDP use `UDP_TABLE_OWNER_MODULE`, which adds the socket's creation time and so guards against PID reuse. Wait for a fresh snapshot taken after the SYN arrived: 50 ms normally, 250 ms under load. Cache `(pid, start time)` to exe path. Skip PID 0 and 4.
7. **A sturdy packet loop.** Drop an oversized packet and continue. Log and retry read errors, and restart the session if needed. Never stop silently.
8. **Default adapter.** Pick the lowest-metric `0.0.0.0/0` route that isn't on the InterMux adapter. Don't use name keywords. Unbound traffic always goes out this way.
9. **VPN targets.** When a bound VPN adapter has no default route, add `0.0.0.0/0` (and `::/0` when it has IPv6) at metric 4096. Remove it with the binding.
10. **IPv6.** If the chosen adapter has no global IPv6 address, reset IPv6 TCP and refuse IPv6 UDP for that binding.
11. **ICMP.** Answer echo requests through `IcmpSendEcho2Ex` pinned to the adapter. Add Windows Filtering Platform rules so ICMP errors (needed for path MTU discovery) can reach the InterMux adapter.
12. **Crash journal.** Record each change (adapter, routes, VPN routes, firewall filters) in `%ProgramData%\InterMux\journal.json` before making it. Undo stale entries when the service starts, and set the service's recovery action to run `intermux-net.exe recover`.

### 5.1 DNS

- Port 53 traffic inside Wintun, over UDP and TCP, goes to the engine's DNS forwarder.
- A query from a bound app is sent through that app's adapter. It uses the binding's DNS setting (auto, a preset or custom), and auto means the adapter's own DNS servers.
- Most Windows apps resolve names through the DNS Client service (`svchost.exe`). Those queries go through the default adapter's DNS servers, with a public resolver as fallback. Per-app DNS isolation therefore holds for apps that do their own DNS or DoH. The UI states this in one line, as the Linux edition's DNS hint does.
- The InterMux adapter's DNS server is set to the engine's address, so Windows sends queries into Wintun while a binding exists.

## 6. The bridge (`InterMux.exe --bridge`, Rust)

It speaks the same protocol as `intermux/gui_bridge.py`: version 1, NDJSON, the same request checks and the same three queues (snapshot, reads, actions). The Rune window needs no protocol changes. The table maps each operation to its Windows version.

| Operation | Windows version |
|----|----|
| `snapshot` | Adapters from `GetAdaptersAddresses` (kind, state, gateway, DNS, rates). Bindings from the service, filtered to the caller's SID. The `engine` setup state. |
| `apps` | Start menu shortcuts (`.lnk` files under ProgramData and AppData), their targets, and recent apps from history. |
| `resolve_app`, `running_apps` | Path checks; a process snapshot with Toolhelp32. |
| `batch` (bind, adopt) | Start the app suspended, register it, resume it, and save it to history. |
| `stop_app`, `kill_app`, `restart_app`, `move_app`, `release_adoption`, `verify`, `set_dns`, `set_limit`, `remove_namespace`, `reconnect`, `teardown_idle`, `reset` | Forward to the service. Process ending happens in the bridge, as the user. |
| `passwordless` | Not used on Windows (setup replaces it); returns `false`. |
| `vpn_*` | `vpn_available: false` at first. Windows VPN adapters still show up as bindable adapters. |
| `save_report`, `open_report`, `open_log`, `open_report_folder` | A zip in `%LOCALAPPDATA%\InterMux\reports`, opened with `ShellExecute`. |
| new: `setup_engine` | The UAC flow in 4.1. |

## 7. Rune window changes (`rust/intermux-ui`)

- Put `#[cfg(unix)]` on the `getuid` check and the `INTERMUX_UI_READY_FD` code. Windows has no Tk fallback, because the window is the only UI.
- On Windows, `bridge_command()` uses the extracted engine with `gui-bridge` and sets `INTERMUX_LAUNCHER`.
- Embed the engine with `include_bytes!` from a path set at build time (`INTERMUX_ENGINE_EXE`). Write it only during `--setup`, into Program Files. Show the setup screen before any bridge exists.
- Show a setup banner or button while `engine.needs_setup` is true. Hide the VPN page and the passwordless switch when the snapshot says they're unavailable.
- Add a Windows app manifest (`asInvoker`, per-monitor DPI aware), an icon and version info. Use the GUI subsystem, so no console window appears.
- wgpu falls back to DX12, then WARP software rendering, then GL, so VMs without a GPU still get a window.

## 8. Build, packaging and tests

Build in GitHub Actions on `windows-latest`. Those runners are real Windows VMs with administrator rights.

1. Fetch `wintun.dll` 0.14.1 and check its SHA-256 (`scripts/fetch-wintun.ps1`). Embed it in the engine with `go:embed`.
2. `go build -trimpath -ldflags "-s -w -X ...Version=..." -o intermux-net.exe ./cmd/intermux-net`
3. `cargo build --release --locked -p intermux-ui` with `INTERMUX_ENGINE_EXE` set, producing `InterMux.exe`.
4. Upload one artifact, `InterMux.exe`, and attach it to `windows-v*` releases.

The end-to-end test runs on the runner with real traffic:

- Install with `InterMux.exe --setup` (no UAC on the runner), and check that the service is running.
- With nothing bound: no InterMux adapter and no capture routes. `curl` to a public site works.
- Bind `curl.exe` through the bridge protocol, then check it gets an answer from `https://api.ipify.org`. Check that the engine counters show the binding's bytes, and that an unbound `curl` still works while the binding is active.
- DNS through the binding works. IPv6 is refused cleanly when the adapter has none.
- Kill the service and check that the routes are back to normal after `recover`.
- Uninstall and check that nothing is left behind.

The runner has one adapter, so the test also adds a second route target: a Hyper-V internal switch or a loopback adapter with NAT, if the runner allows it. That shows bound and unbound traffic leaving by different adapters. If it doesn't allow it, the second-adapter check is manual and is written down as such.

Go unit tests (route complement, NAT table, DNS policy, journal replay, bridge validation) and Rust tests also run on Linux.

## 9. Work breakdown

Each worker gets its own git worktree and branch from `feat/windows-v3` and a written spec. I review and merge, then CI tests run after the build is done, not in parallel with it.

| Work item | Scope | Files |
|------|-------|-------|
| W1 Engine data plane (Go) | Section 5 and 5.1 | `windows/engine/internal/{netstack,tun,nics,pidmap,dns,engine,journal}` |
| Go service entry (done) | `service run`, `daemon`, `recover`, the all-users pipe | `windows/engine/cmd`, `internal/{ipc,service}` |
| R Windows side in Rust | Sections 4.1, 4.2, 6, 7 and 8: bridge, setup, uninstall, window changes, packaging, CI build | `rust/intermux-ui`, `.github/workflows/build_windows.yml`, `scripts/` |
| W4 Tests and docs | The end-to-end suite in section 8, `windows/README.md`, the main README platform table, the changelog, and fixing the "Windows stays in 2.x" lines in `docs/HANDOFF.md` and `docs/v3-plan.md` | after W1 and R merge |

The interfaces between W1, W2 and W3 are fixed before they start:

- the pipe methods stay as they are on `feat/windows-2.2.1`;
- `intermux-net.exe`: `service run`, `daemon`, `recover`, `check`, `interfaces`, `version`;
- `InterMux.exe`: `--bridge`, `--setup`, `--uninstall`, `--version`; build variables `INTERMUX_ENGINE_EXE`, `INTERMUX_ENGINE_VERSION`, `INTERMUX_WINTUN_DLL`.

## 10. Decisions to make

1. **Code signing.** An unsigned `InterMux.exe` gets a SmartScreen "Windows protected your PC" warning, and the user has to click "More info, Run anyway". A certificate (or SignPath for open source) removes it. Until then, the README says how to get past the warning.
2. **Rune dependency.** Fork `anomalyco/rune` to your account before the stable release. Windows builds fetch it as well.
3. **Release naming.** `windows-v3.0.0-beta.1` as its own tag, next to `linux-v3.0.0-beta.*`.
4. **Per-app DNS through the DNS Client service.** Accept the limitation in 5.1 for the beta. Stricter isolation would need a filter on the DNS Client's own traffic, which is later work.
5. **Arm64.** Wintun and Go support it. Leave it out of the first beta.

## 11. Risks

- gVisor across all public internet traffic of bound apps costs some CPU. That's fine for browsers and downloads. Throughput should be measured on a gigabit link before stable.
- Security tools that inspect traffic or install their own filter drivers may conflict with Wintun capture routes. Corporate VPN clients that force all traffic may override our routes. Detect that and say so in the window.
- Without code signing, some antivirus tools flag a new unsigned exe that drops another exe. Signing fixes most of this.
