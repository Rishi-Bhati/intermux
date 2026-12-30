# InterMux Release Notes

## v3.0.0 — Linux, Windows, and Android

InterMux 3.0.0 is the stable release for Linux, Windows, and Android.

### What's new

* **Android app (new).** For Android 10 and newer on 64-bit ARM, without root. Route apps through Wi-Fi, mobile data (each SIM on dual-SIM phones) or Ethernet, with saved routes, auto-restore, Undo, Recently removed, DNS and speed limits, home-screen widgets, app shortcuts, a Quick Settings tile, pings, and two looks (InterMux or Material You on Android 12+).
* **Windows desktop app (`InterMux.exe`).** Single file with the Rune window, tray icon (**InterMux tray** in the Start menu, with **Start at sign-in** off by default), setup, Wintun-based Go engine, per-user isolation on shared computers, and an uninstall flow that removes the background service.
* **Saved routes and auto-restore (Linux, Windows, Android).** Routes survive closing the window, restarts, and reboots. While a route's network is away, traffic is paused instead of leaking onto another network, and restored automatically when the same network returns.
* **Card layout, drag and drop, and Settings (Linux and Windows).** Network cards hold their apps with status, **Details**, **+ Route an app**, **Launch queue**, **VPN** (Linux), and **Settings** (Saved routes, Recently removed, Newsletter, Authorization/Passwordless on Linux, Recovery, Diagnostics, Updates, and About with open-source licences). Drag apps between cards or drop app icons onto the window (Wayland, X11, and Windows).
* **Move without restarting and reconnect open connections.** Move a running app to another network without closing it (on Linux, when it is alone in its route). **Reconnect open connections when moving an app** is on by default so open connections switch to the new network.
* **Tray "Move to" (Linux and Windows).** Move any routed app to another network or **Default network** straight from the tray.
* **Two Wi-Fi cards on the same router (Linux).** Each card carries its own downloads.
* **Update notices and optional release newsletter.** InterMux checks `update.json` on GitHub at most once a day and shows a notice without installing anything; Settings → Updates turns it off. The optional newsletter is offered from the third opening once a route has worked; **Maybe later** brings it back once, 3 days later at the earliest. It is never offered more than twice, and never after **Don't ask again** or a sign-up; you can sign up any time in Settings. A beta version signs up for beta and stable news; a stable version signs up for stable news only.
* **Cleaner bug reports and firewalld fix.** Personal details (names, addresses, network names, tokens, and account IDs) are replaced with placeholders before writing a report or sharing a log on every platform. On Linux, `nft` is now required and `conntrack` is optional; firewalld works again with the packaged build.

### Install or update

* **Linux:** `curl -fsSL https://intermux.me/install.sh | sh` (or `intermux-linux-x86_64.tar.gz` and `.sha256` from the release)
* **Windows (PowerShell):** `irm https://intermux.me/install.ps1 | iex` (or download `InterMux.exe` from the release)
* **Android:** download `intermux-android-3.0.0+a5-release.apk` and `intermux-android-3.0.0+a5-release.apk.sha256` from the [3.0.0 release](https://github.com/Rishi-Bhati/intermux/releases/tag/linux-v3.0.0), verify the checksum, and open the APK on your phone.

### Known limitations

* **Linux:** Moving a running app without restarting it works only when the app is alone in its route; otherwise use **Close and reopen**. The pre-built bundle requires glibc 2.35 or newer.
* **Windows:** `InterMux.exe` is not code-signed yet, so SmartScreen warns (**More info**, then **Run anyway**). Apps that resolve names through the Windows DNS Client service use the default network's DNS even when routed.
* **Android:** Only one VPN app can run at a time, InterMux cannot stop or restart other apps, DNS lookups without an owning app use the default network when routed apps span multiple networks, and pings get replies only while all routed apps share one network and none is waiting.
* InterMux changes system networking; try it first on a machine where you can recover from a mistake.

---

## v3.0.0-beta.1 — Background daemon and tray (beta, historical)

This was a pre-release beta for testing.

### What's new

* **Background daemon.** `intermuxd` runs as you, not as root. systemd starts it when the tray or the window needs it. It keeps a live view of your interfaces, your routed apps and their traffic, and it never changes anything itself.
* **Tray.** "InterMux tray" is in the application menu. Its icon shows how many apps are routed, with an amber dot when a connection with your apps needs attention, and its tooltip shows live speeds. The menu lists each interface with its status and speed, your apps with Restart and Stop, speed-limit presets, Open InterMux, Start at sign-in and Quit. With passwordless mode (2.2.0) its actions do not ask for a password. On a desktop without a tray area, such as stock GNOME without the AppIndicator extension, it keeps running and only sends notifications.
* **Notifications.** You are told when a connection with your apps drops or comes back, and when one of your apps exits.
* **A live window.** The window refreshes as soon as the daemon reports a change. Opening InterMux again brings the open window to the front instead of opening a second one. The status line says when an app exits.
* **`intermux events`.** A new command prints live events from the daemon, for example `intermux events --topics interfaces,bindings,traffic --json`.

### Install the beta

Install it with the one-line installer, using the beta's version number:

```bash
curl -fsSL https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/get/install.sh | sh -s -- --version 3.0.0-beta.1
```

The installer never picks a pre-release unless `--version` names it. To go back to 2.2.1, run the same command with `--version 2.2.1`.

### Known limitations

* There are no saved setups yet. They come in 3.0.0.
* The traffic graphs in the window still sample on their own.
* The daemon starts at the next login after install, or when the tray or the window first needs it.
* The window's daemon features need the daemon binary that the pre-built bundle includes.

### Feedback

Use the **Report issue** button in the window, or run `intermux report` in a terminal. Either one writes a bug report zip. Nothing is uploaded, so attach the zip to your report yourself.

---

## v2.2.1 — Password switch in the window

InterMux 2.2.1 is a small update to the Linux edition.

### What's new

* **Turn password prompts on or off from the window.** "No password prompts" in the window header is now a
  checkbox. Tick it to stop InterMux asking for your password; untick it to be asked again. Changing it always
  asks for an administrator password, even while the mode is on, so a program running as you cannot change it.
  It only changes the setting for your own user. `sudo intermux passwordless on|off` still works.

### Fixes

* **No more contradictory hint.** With passwordless mode on, the line under the Queue still said Start all asks
  for your password. It now matches the setting.

### Install or update

`curl -fsSL https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/get/install.sh | sh`

---

## v2.2.0 — No more password prompts (opt-in)

InterMux 2.2 can make its network changes without asking for your password, if you turn that on. It is off by default, and the root helper is tightened so that users on a shared computer cannot change each other's apps.

### What's new

* **Don't ask for my password (opt-in).** When it is on, InterMux makes its changes without a password prompt,
  from your own local, active session. SSH and other inactive sessions still get the prompt. It takes effect at
  once, with no need to log in again.
* **The installers ask once.** `install.sh` and the one-line installer ask "Don't ask for your password for
  InterMux? [y/N]". The default is no. `--passwordless` and `--no-passwordless` answer it in advance.
* **A reminder in the window.** The window header shows "No password prompts" while the mode is on for you.

The trade-off: a program running as you can then make InterMux changes without asking, such as binding an app
or changing DNS. It does not get root, and it cannot change this setting, which needs sudo.

### Security

* **Released apps stay under your limits.** Releasing an already running app returns its processes to their own
  place in the system's process tree, not the top level, so the limits set for your user keep applying.
* **Users cannot touch each other's apps.** On a shared computer, one user can no longer stop, restart, move or
  replace another user's apps, or change the DNS or speed limit of an interface that another user's apps use.
* **Safer helper files.** The helper sets its own file permissions, and its lock file and runtime folder are only
  accessible to root.
* **Browser profile folders.** InterMux no longer takes over a folder owned by someone else, and Firefox profile
  lookup no longer checks paths outside your home.
* **Adoption limit.** At most 20 already-running apps can be shifted per user at a time.

### Turn it on or off

```bash
sudo intermux passwordless on               # for the user who ran sudo
sudo intermux passwordless on --user NAME   # for another user
sudo intermux passwordless off              # for the user who ran sudo
sudo intermux passwordless off --all        # for everyone, and removes the rule
intermux passwordless status                # shows whether it is on for you
```

### Install or update

Run the one-line installer shown in the [README](README.md#quick-install) to install or update:
`curl -fsSL https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/get/install.sh | sh`

To turn passwordless mode on during the install, or to keep it off without the question, add `--passwordless` or
`--no-passwordless`:
`curl -fsSL https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/get/install.sh | sh -s -- --passwordless`

---

## v2.1.1 — Fixes

InterMux 2.1.1 is a small bugfix release for the Linux edition.

### Fixes

* **Resize arrows only over the gaps.** The up/down and left/right resize arrows no longer appear over the
  New binding, Queue and Bindings boxes. They show only over the gaps you can drag.
* **WireGuard VPNs on older NetworkManager.** Connecting a WireGuard VPN with "Only for apps I route through
  it" ticked failed on NetworkManager older than 1.42, such as the 1.36 in Ubuntu 22.04. It connects now, and
  the VPN still never becomes the system's default route.
* **DNS check in new namespaces.** The pre-built bundle skipped the check of which DNS servers answer from
  inside a new namespace, so the servers were used unchecked. The check now runs there too.

Speed limits and VPN tunnel routing were re-tested end to end for this release: speed caps measured accurate from
0.5 to 1000 Mbit/s in both directions, and an app bound to a WireGuard tunnel used the tunnel, its DNS worked, and
nothing leaked onto the normal route while the tunnel was down.

### Install or update

Run the one-line installer shown in the [README](README.md#quick-install) to install or update:
`curl -fsSL https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/get/install.sh | sh`

---

## v2.1.0 — New window, DNS and speed limits

InterMux 2.1 has a new main window. It lists every interface and the apps routed through it in one table,
and it adds DNS and speed limits for each interface, and VPN connections, from the app itself.

### What's new

* **A new main window.** The window has three parts: New binding (where you pick the interface, the app,
  DNS and speed limits), Queue (the apps waiting to start) and Bindings (one row per interface, with the
  apps routed through it underneath). Drag the gaps between the parts to resize them.
* **Live numbers in the table.** Each row shows its status, process IDs, download and upload speed, a small
  graph of the last minute, its speed limit, DNS and public IP.
* **Buttons follow your selection.** Select an app and you get Check public IP, Restart, Stop, Open log,
  Move to… and Force quit. Select an interface and you get DNS servers…, Speed limit… and Remove
  namespace…. Right-click offers the same actions.
* **DNS for each interface.** Choose Automatic, Cloudflare, Google or Quad9, or Custom… to type up to four
  IPv4 servers. You can change the DNS of an interface later, and running apps pick up the change.
* **Speed limits.** Cap the download and upload speed of an interface in Mbit/s, when you add an app to the
  queue, or later from the interface's Speed limit… button.
* **VPN connections from the app.** The VPN connections… button connects, disconnects and imports WireGuard
  (.conf) and OpenVPN (.ovpn) connections. With "Only for apps I route through it" ticked (the default), a VPN
  connected this way only carries the apps you route through it.
* **Restart, move and remove.** Restart an app in its interface with the same profile, move it to another
  interface (it restarts there), or remove an interface's namespace with everything in it.
* **Recent apps.** The Application field remembers the last 20 apps you routed, with their interface and DNS.

### Fixes

* **Shifted apps keep their name lookups.** Moving a running app with "Shift current session" no longer
  breaks name resolution. Lookups use the normal route, so resolvers that only another link can reach keep
  working.
* **Shifted apps fall back to IPv4 at once.** IPv6 connections of a shifted app fail straight away instead of
  hanging, so apps switch to IPv4 without delay.
* **Replies get through.** Replies to a shifted app are no longer dropped on systems with strict
  reverse-path filtering.
* **firewalld no longer blocks apps.** While a namespace exists, InterMux adds its link to firewalld's
  trusted zone, so apps bound to a WireGuard tunnel or another link outside firewalld's default zone are not
  blocked.

### Install or update

Run the one-line installer shown in the [README](README.md#quick-install) to install or update:
`curl -fsSL https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/get/install.sh | sh`

Several features in this release were inspired by Exordio's fork, [Exordio/intermux](https://github.com/Exordio/intermux).

---

## v2.0.1 — Linux fixes

* **Firefox profiles.** A symlinked Firefox profile root (for example one managed by a dotfile tool) no longer stops InterMux from reading the other roots, so Snap or Flatpak Firefox profiles are still found.
* **Security reports.** SECURITY.md sends every security and bug report to the Reportary portal. The bug report zip is created from the GUI's **Report issue** button or `intermux report`.
* **Internal.** Removed an unused field from the scroll helper in the GUI.

---

## v2.0.0 — Linux Overhaul

InterMux on Linux has been rewritten as a Python package. The window runs as your normal user,
and only a small helper, started through polkit, makes the network changes as root. Applications
still launch as you, with your profile and data.

### What's new

InterMux 2.0 is the biggest change since the first Linux release. It is safer, works with more
applications, and installs like any other program.

* **Route apps that are already running.** "Shift current session" moves a running application
  onto a chosen interface without restarting it. While it is routed, its traffic cannot leak out
  any other interface.
* **Assign many apps at once.** Assign sets up every selected application with a single
  authorization prompt.
* **Brave and other Chromium browsers.** Each interface gets its own browser profile, so a
  browser that is already open no longer blocks the new binding.
* **Name lookups inside each namespace.** Each namespace has its own DNS resolver, so name
  resolution does not depend on the host's `/etc/resolv.conf`.
* **Routing resets itself.** On systemd systems, a watcher tears down routing when a bound app
  exits, so the network is not left changed.
* **Privilege split.** The window and CLI run as you. Only a small helper, started through polkit,
  runs as root.
* **Bug reports stay on your disk.** The report dialog saves a zip you can attach to an issue.
  Nothing is uploaded automatically.
* **Pre-built bundle.** One download runs on glibc 2.35 and newer. Installing was tested on
  Ubuntu 22.04 and Debian 12.

### Features

* **Installable and runnable.** Install with `sudo ./install.sh` to get a system-wide program, a
  launcher entry and a polkit policy. Or run from source with `python3 -m intermux`.
* **Unprivileged GUI and CLI.** Listing interfaces, listing apps, status and the dependency check
  need no root. Changes ask for authorization once through the system's polkit prompt.
* **One network namespace per interface.** Each bound interface gets its own namespace, connected
  to the host with a veth pair, with its own routing table and rules. Traffic from a bound app
  always leaves through its interface.
* **Application picker.** Choose apps from the installed desktop applications, with search. Apps
  that cannot be bound are shown greyed out with the reason.
* **Public IP check.** Verify the public IP seen from any binding.
* **Safer cleanup.** Teardown idle removes plumbing for bindings with no running app. Reset
  everything removes all InterMux setup, and can also stop the apps it started.
* **Firefox profiles.** Use your default profile, or a separate profile per interface when Firefox
  is already running.
* **Logs per binding.** Each app's output goes to `~/.local/state/intermux/logs/`. The GUI can open
  it with one click.
* **Dependency check.** `intermux check` lists what is missing and how to install it.
* **Distribution.** Build with PyInstaller, uninstall with `sudo ./uninstall.sh`, and starting points
  for Arch, Debian and Fedora packaging are included (untested).

### Changes

* Python 3.9 or newer is required (was 3.6).
* There are no third-party Python dependencies.
* The old `core/`, `gui/` and root `cli.py` files are replaced by the `intermux` package.
* Logs moved from `~/.local/share/intermux/intermux.log` to per-binding files under
  `~/.local/state/intermux/logs/`.
* IPv4 forwarding is set through `/proc`. The `sysctl` tool (procps) is still used inside each namespace for the DNS redirect.

### Known limitations

* Flatpak apps cannot be bound yet.
* IPv4 only. Virtual and VPN interfaces are not offered for binding.

---

## v2.0.0 — Windows Proxy & App Launcher Fixes

### 🪟 Windows Platform Enhancements

* **SOCKS5 Proxy Environment**: Fixed an issue where the proxy environment variables were injecting the `http://` scheme instead of `socks5://`, causing applications to fail connection handshakes. All variables now strictly enforce `socks5://`.
* **Console Applications Support**: Console applications like `cmd.exe` and `powershell.exe` now properly spawn their own interactive windows when launched through the GUI or CLI, fixing failures when InterMux is compiled as a standalone `.exe`.
* **Fuzzy App Finder**: The advanced fuzzy finder for resolving application names without exact paths has been transferred to **Phase 2**. 
* **Performance Note**: Network speed over the proxy is currently a little slow. We are actively finding out ways to improve throughput and reduce proxy overhead in upcoming releases.

---
## v1.2.0 — Windows Support (Phase 1)

### 🪟 Windows Platform — Phase 1 (SOCKS5 Proxy Engine)

InterMux now runs on **Windows 10 and Windows 11**.

Because Windows has no equivalent to Linux network namespaces, a different approach is used:
a local **SOCKS5 proxy server** is started per interface (bound to that adapter's IP), and
the target application is launched with proxy environment variables injected. Traffic exits
through the correct physical NIC.

#### What's new

* **`windows/` directory**: Entirely separate from the Linux codebase — zero cross-sharing.
  * `windows/core/interface.py` — adapter detection via psutil + PowerShell fallback
  * `windows/core/proxy_engine.py` — asyncio SOCKS5 proxy server (TCP, Phase 1)
  * `windows/core/app_launcher.py` — app launcher with proxy env vars; Firefox profile + `user.js` auto-config; Chrome/Edge `--proxy-server` flag injection
  * `windows/core/platform_utils.py` — UAC, DNS, process detection, Firefox helpers
  * `windows/gui/app.py` — Tkinter GUI (same dark theme as Linux)
  * `windows/cli.py` — CLI with same command surface (`list`, `assign`, `check`, `clear`, `reset`)
* **Standalone `.exe`**: `windows/intermux_windows.spec` for building `InterMux.exe` via PyInstaller
* **Both distribution modes**: `.exe` for end users, Python project for developers
* **~1–2ms proxy overhead** per TCP connection — documented in the GUI and README
* **Zero additional dependencies**: only `psutil` required at runtime; Tkinter ships with Python

#### Known limitations (Phase 2 planned)

* UDP traffic (gaming, VoIP) not yet supported — SOCKS5 UDP relay coming in Phase 2
* Apps that ignore proxy env vars not yet supported — DLL-based socket binding coming in Phase 2

---

## v1.1.0

### 🚀 Features & Enhancements

* **Smart Interface Filtering**: The GUI dropdowns now automatically filter out virtual network interfaces (like `veth`, Docker bridges, `tun`/`tap`, and VM networks) to reduce clutter and prevent user confusion. You'll only see real physical or tethered interfaces.
* **Flawless Firefox Isolation**: Firefox integration has been completely overhauled. 
  * InterMux now always launches Firefox with a persistent, per-namespace profile (`intermux-<iface>`) and the `-new-instance --no-remote` flags.
  * This guarantees that namespaces never conflict with your main running Firefox instance, bypasses "Firefox is already running" lock errors entirely, and keeps your browsing data isolated per interface.
* **Robust Multi-Interface Routing (Policy Routing)**: Fixed a critical bug where assigning multiple interfaces (e.g., WLAN and USB tethering) would result in no internet access on some interfaces due to default routing table conflicts. InterMux now uses strict Policy Routing (with dedicated private routing tables and `ip rule` priorities per namespace) to guarantee that traffic from a namespace *always* exits via its assigned physical interface.

### 🛡️ Cross-Distro Hardening & Reliability

* **Persistent Comprehensive Logging**: InterMux now writes detailed debug logs, including full stack traces for errors, to `~/.local/share/intermux/intermux.log`. This makes cross-distro troubleshooting significantly easier.
* **Deterministic Subnet Generation**: Namespace subnets are now derived deterministically from an MD5 hash of the interface name, ensuring stable subnets across application restarts (fixing issues with Python's randomized `hash()`).
* **Smart Tool Path Auto-Detection**: Core system tools (`iptables`, `ip`, `sysctl`) are now auto-detected using `shutil.which` with sensible fallbacks (`/usr/sbin/`). It also intelligently detects `iptables-legacy` and `iptables-nft`, ensuring out-of-the-box compatibility across Arch, Ubuntu, Fedora, Alpine, openSUSE, and more.
* **Cleaner Reset & Teardown**: The `Reset Everything` feature has been upgraded to properly clean up all custom policy routing rules, private routing tables, and specific `iptables` NAT MASQUERADE rules added by InterMux. Harmless teardown errors (like "FIB table does not exist") are now silently logged as debug info rather than spamming the console as warnings.
