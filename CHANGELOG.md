# Changelog

All notable changes to InterMux are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Earlier releases are described in [release_notes.md](release_notes.md).

## [Unreleased]

## [3.0.0] — 2026-12-30

First stable 3.0 release for Linux, Windows and Android. Includes everything from the 3.0 betas plus the additions and fixes below.

### Added

- **InterMux for Android.** The first public Android release, for Android 10 and newer on 64-bit ARM, without root.
  - Route each app through Wi-Fi, mobile data or Ethernet, with saved routes, auto-restore, Undo, Recently removed, and DNS and a speed limit for each network, as on the desktop.
  - On a dual-SIM phone each SIM can be its own network. Apps routed to the SIM that is not set for mobile data wait until you switch it in Android's settings.
  - Home-screen widgets: Network board, App switch and, on dual-SIM phones, Data SIM. There are also shortcuts that open an app through a network, and a Quick Settings tile.
  - Two looks: InterMux, or Material You with the colours of your wallpaper (Android 12 and newer).
- **Tray icon on Windows.** The same icon and menu as on Linux: your networks and routed apps, with Stop, Restart, Release and speed limits, and a notice when a network goes away, comes back or a routed app closes. It is part of `InterMux.exe`: open "InterMux tray" from the Start menu. "Start at sign-in" in its menu is off until you turn it on. Uninstalling InterMux removes the icon and that entry.
- **"Move to" in the tray (Linux and Windows).** Every routed app lists the available networks and "Default network", with the current one marked. A move follows the app's "When already running" choice. If that choice is to ask, InterMux opens on the "Application running" question for that app, and nothing changes until you answer. "Default network" takes the app off its route without closing it.
- **Reconnect open connections when moving an app (Linux and Windows).** A new Settings switch, on by default. When an app moves (Move without restarting, a route taken off an app, the watcher following a network, or routing an app that already runs), its open connections end and it reconnects on the new network: TCP is reset, and UDP/QUIC gets an ICMP port unreachable for the flows that were open, for up to two minutes. Turn it off to keep downloads and SSH sessions on the old network until they close.
- **Reconnect open connections when moving an app (Android).** The same Settings switch, on by default, in both looks. The Move application dialog and the App switch widget's sheets say what happens to open connections, following the switch.
- **Pings from routed apps (Android).** IPv4 and IPv6 pings now get replies through the app's network. Android does not tell InterMux which app sent a ping, so a ping gets no reply while routed apps use different networks, or while one of them waits for its network. It never leaves through another network.
- **Update notices (Linux, Windows and Android).** When a newer InterMux is published, the window and the Android app say so, with "What's new", how to update this kind of install, and "Skip this version". InterMux never downloads or installs an update itself. The check runs when InterMux opens, at most once a day. It reads one public file on GitHub and sends nothing about you or your computer. Settings → Updates has "Check now" and switches for the check and for beta versions. Stable versions hear only of stable versions. On Linux, `intermux update --check` prints the same answer, and the Tk window shows it on one line.
- **Open reporting portal (Android).** Settings → Diagnostics has the same button as on Linux.
- **Email about new versions (optional).** Settings has a Newsletter section on Linux, Windows and Android. InterMux also offers it on the routes page, from the third opening once a route has worked. "Maybe later" brings it back once, 3 days later at the earliest; it is never offered more than twice, and never after "Don't ask again" or a sign-up. You can sign up any time in Settings. A beta version signs up for beta and stable news; a stable version signs up for stable news only. Before you sign up, InterMux only asks the mailing-list server whether sign-up is open. When you sign up, it sends the address and name you typed, plus its version, platform and a random number. While you are signed up, it checks about once a day whether you still are. You can cancel a pending sign-up or unsubscribe right in Settings; if you are offline, InterMux remembers and tries again later. The website has the same form, and `intermux newsletter` prints the page.
- **Open-source licences (Linux, Windows and Android).** Settings → About opens the third-party notices for all bundled libraries, fonts, and components.

### Changed

- **Moving the only routed app (Windows).** The move is now one step. It no longer interrupts the connections of your other apps.
- **Clearer words in the Linux tray.** "Daemon not running" is now "InterMux's background service is not running".
- On Linux, `nft` (nftables) is now a required tool, also for apps that InterMux starts in their own network. `conntrack` is optional.
- **One way to clean reports (Linux, Windows and Android).** Names, IP and MAC addresses, Wi-Fi and carrier names, account identifiers, e-mail addresses, URL queries and tokens are replaced with placeholders before a report is written or a log is shared, also in file names. The same value has the same placeholder within one report. The cleaning does not know every way to write a detail, so look through a report before you share it.
- **Several users on one computer (Windows).** Reset removes your own routes, and the window shows your own. DNS servers and speed limits belong to the user who set them and apply to that user's routes. "Reconnect open connections" is one setting for the computer and can be changed while no other user has a route. An administrator can reset everything.
- **The engine's folder (Windows).** The engine's folder in `C:\ProgramData` belongs to the administrators. Setup and the engine check that each time and move any other folder of that name aside. Your routes stay when you update. If the folder had to be moved aside, the engine starts without its saved routes, and the window says where the old folder is. Your saved routes stay in InterMux's list. Set them again for apps that are running; with "Route saved apps when they start, even if started outside InterMux" on in Settings (it is off at first), saved routes that restore automatically also apply again by themselves. This also happens after you click "Continue" in Explorer to open that folder, because Windows then gives your account rights to it. To read a log, use a report, or an editor started as administrator.
- **Updating a computer with several users (Windows).** If another user is signed in while you update, their InterMux tray shows no engine until they start InterMux again or sign in again.

### Fixed

- **Reports on Windows have the engine's log.** The engine sends the last part of `engine.log` and `setup.log`, without anything about other users. A report on Windows and Android lists the files that are missing and why.
- **A failed setup says why (Windows).** The window shows the error that setup left.
- **Uninstalling on Windows removes the background service.** The install script's uninstaller left the InterMuxEngine service behind. Windows now asks for administrator rights to remove it; if you refuse, nothing is removed and InterMux says so.
- **The Linux tray shows a moved app on its new network.** After a move without restarting, the tray still listed the app on the old network. It also kept listing apps whose route was removed while they ran.
- **Routes through a VPN come back after a reconnect (Windows).** When a VPN's adapter went away and came back, Windows had dropped the route InterMux had added for it, and routed apps stayed without a connection. InterMux now adds the route again.
- **The engine log can be opened (Windows).** Administrators can read `engine.log`.
- **Network cards inside a Hyper-V virtual machine (Windows).** InterMux took them for virtual adapters. They are now treated as real networks.
- **Newsletter offer timing and cancellation (Linux, Windows and Android).** The newsletter offer waits until any update notice is dismissed, and pending cancellations remain visible across restarts until finished. Cancelling a queued or browser-check attempt leaves any earlier sign-up untouched.
- **Newsletter reminder timing (Linux, Windows and Android).** Choosing "Maybe later" brings the newsletter card back once after 3 days regardless of version; a second "Maybe later", "Don't ask again", or any sign-up stops the card for good.
- **Newsletter status line (Linux, Windows and Android).** After you confirm a sign-up, the line about the confirmation email no longer stays on the page.
- **Two Wi-Fi cards on the same router (Linux).** Two Wi-Fi cards on the same router now each carry their own downloads.
- **firewalld with the packaged build (Linux).** Works again with firewalld when installed from the package.
- **Dialog positioning on Android 10.** Dialogs stay steady when the keyboard grows a line.

## [3.0.0-beta.2.1] — 2026-12-06

This is a small follow-up to 3.0.0-beta.2, for testing. 2.2.1 remains the stable release. Linux and Windows have the same features. Everything in 3.0.0-beta.2 still applies.

### Changed

- **The window is back to its original design.** Network cards hold their apps, with a Details panel and "+ Route an app". The Launch queue and VPN pages are back too. The features of beta.2 now sit inside this design:
  - Each app shows its status on its card: Routed, Not running, "Waiting for <network>" with Restore now, or Failed with Retry.
  - Details has Remove route, Start/Restart, Stop, Move…, Open log and Force quit, and the "Restore automatically" and "When already running" choices.
  - Undo is in the status line at the bottom of the window.
  - Drag an app from one network card to another, or onto the "Default network" zone that appears while you drag.
- **File drops work on Wayland.** This was tested on KDE Plasma. The beta.2 limitation no longer applies.

### Added

- **Settings page.** It has these sections:
  - **Saved routes**, with two switches: restore routes automatically, and route saved apps even when they are started outside InterMux.
  - **Recently removed**, with Restore and Forget.
  - **Passwordless** (Linux).
  - **Recovery**, with Re-apply saved routes and Reset everything.
  - **Diagnostics**, with the last report.
  - **About**, with the version and platform. On Windows it also shows whether the engine runs.
- **Drag an app icon onto InterMux to route it.** On Linux, drag from the application menu, the task manager, the desktop or the file manager. On Windows, drag from Explorer, the desktop or the Start menu. Drop it on a network card to route the app through that network, or anywhere else in the window to choose the network.

## [3.0.0-beta.2] — 2026-12-06

This is a pre-release for testing. 2.2.1 remains the stable release. It is also the first Windows test build of InterMux 3 (`InterMux.exe`). Linux and Windows have the same features.

### Added

- **Saved routes.** Routes are remembered across closing the window, restarts and reboots. A saved route whose app is not running stays listed as "Not running", with a Start button.
- **Auto-restore.** Settings → Saved routes → "Restore routes automatically when their network comes back" is on by default. While a route's network is away, the app's traffic is paused. It is never sent through another network, and the network is shown as "Waiting for <network>". When the same network comes back, the route is re-applied within a few seconds and a notice says so. When the same Wi-Fi network appears on a renamed or replaced adapter, the route moves there. With the setting off, routes are removed when their network goes away, and the apps use the default network.
- **Route saved apps when they start.** Off by default. With "Route saved apps when they start, even if started outside InterMux" on, a saved app is routed when it starts, even if you started it outside InterMux.
- **Remove route.** One click removes a route. The app keeps running and goes back to the default network. Undo is offered for 8 seconds, or with Ctrl+Z. Settings has a "Recently removed" list of the last 20 routes, with Restore and Forget.
- **Drag and drop.** Drag an app onto another network to move it, or onto "Default network" to remove its route. Drop an app file from the file manager onto a network to route it: `.exe` or `.lnk` on Windows, `.desktop` or an executable on Linux under X11. File drops do not work on Wayland.
- **Move without restarting.** A running app can be moved to another network without restarting it. On Linux this works for an app that is alone in its route. Otherwise InterMux offers Close and reopen.
- **Fewer clicks.**
  - One routes table, with buttons on every row: Start/Restart, Close, Move and Remove route. Each network has an "Add app" popup.
  - The Launch queue page is gone.
  - Confirmations are kept only for Force quit, Reset everything, and removing all routes on a network with running apps.
  - Each row has a ⋯ menu.
  - Keyboard shortcuts: Delete removes a route, Ctrl+R restarts, Ctrl+W closes the app, Ctrl+1 to Ctrl+9 moves the app to network N, Ctrl+N opens Add app, F5 refreshes, and Ctrl+Z undoes.
- **Remembered choice.** The "already running" question can be remembered per app.
- **Network names.** Networks are titled by their Wi-Fi name (SSID) where there is one.
- **Window memory.** The window remembers its size, page and layout.

### Fixed

Found in the first Windows test:

- A routed app whose launcher exits at once, such as Firefox, showed "Stopped" and "0 routed".
- The Windows engine log was always empty.
- Edit DNS and Speed limit could never be used on Windows.
- After a System Restore removed InterMux's files, setup was not offered again.

### Known limitations

- File drops do not work on Wayland.
- On Linux, "Move without restarting" works only when the app is alone in its route. Otherwise use Close and reopen.
- The Windows exe is not code-signed yet, so SmartScreen warns. Choose More info → Run anyway.
- On Windows, apps that resolve names through the Windows DNS Client service use the default network's DNS, even when routed. Apps with their own DNS (for example a browser with secure DNS) use the routed network.

## [3.0.0-beta.1] — 2026-11-18

This is a pre-release for testing. 2.2.1 remains the stable release.

### Added

- **Background daemon (beta).** `intermuxd` runs as your user, not as root. systemd starts it on demand through a user socket unit (`intermuxd.socket`), and the installer enables it for all users. It watches interfaces, your routed apps and their traffic, and tells the window, the tray and the CLI when something changes. It never changes anything itself. The protocol is in `rust/intermux-common/src/protocol.rs`.
- **Tray (beta).** `intermux-tray` is shown as "InterMux tray" in the application menu. Its icon shows how many apps are routed, with an amber dot when a connection with your apps needs attention. Its tooltip shows live speeds. Its menu lists each interface with its status and speed, your apps with Restart and Stop (Release for shifted apps), speed-limit presets (No limit, 1, 5, 10, 25, 50 and 100 Mbit/s), Open InterMux, Start at sign-in and Quit. It sends notifications when a connection with your apps drops or comes back, and when one of your apps exits. On a desktop without a tray area, such as stock GNOME without the AppIndicator extension, it keeps running and only sends notifications. With passwordless mode (2.2.0), its actions do not ask for a password.
- **`intermux events`.** A new command prints live events from the daemon: `intermux events [--topics interfaces,bindings,traffic] [--json]`.
- **Packaging and CI.** The Linux bundle includes the Rust daemon and tray. Systemd user units and the tray's desktop entry are installed. The Arch, Fedora and Debian recipes build the Rust parts, and CI builds and tests the Rust code.

### Changed

- **Window.** It refreshes as soon as the daemon reports a change. Opening InterMux again brings the open window to the front instead of opening a second window. The status line says when one of your apps exits. Without the daemon, the window works as before.
- **Installer.** The one-line installer never picks a pre-release. A pre-release is installed only with `--version 3.0.0-beta.1`.

### Known limitations

- There are no saved setups yet. They come in 3.0.0.
- The traffic graphs in the window still sample on their own.
- The daemon starts at the next login after install, or when the tray or the window first needs it.
- The window's daemon features need the daemon binary that the pre-built bundle includes.

## [2.2.1] — 2026-11-18

### Added

- **Password switch in the window.** The header's "No password prompts" is now a checkbox. Tick it to stop InterMux asking for your password, or untick it to be asked again. Changing it always asks for an administrator password, even while the mode is on: the window runs `/usr/lib/intermux/intermux-passwordless` through pkexec, under a new polkit action, `org.intermux.passwordless`, which the `intermux` group rule never covers. It changes the setting only for your own user; `--user` and `--all` still need sudo.

### Fixed

- **Contradictory password hint.** With passwordless mode on, the line under the Queue still said "Start all asks for your password once for the whole queue". It now follows the setting and says Start all runs without a password prompt.

## [2.2.0] — 2026-11-18

### Added

- **Don't ask for my password (opt-in).** `sudo intermux passwordless on [--user NAME]` adds your user to a new `intermux` group and installs a polkit rule, so the InterMux helper runs without a password for members of that group. The rule only applies from a local, active session; SSH and other inactive sessions still get the password prompt. `sudo intermux passwordless off [--user NAME | --all]` turns it off, and `intermux passwordless status [--json]` shows whether it is on. The change takes effect at once, without logging in again. Only sudo can change the setting; pkexec cannot. On polkit 0.105 (Ubuntu 22.04) the rule is a `.pkla` file, and on newer polkit it is a JavaScript rule.
- **Installer question.** `install.sh` and the one-line installer ask "Don't ask for your password for InterMux? [y/N]" once. The default is no. `--passwordless` and `--no-passwordless` answer the question in advance. Uninstalling InterMux or removing its package turns the mode off and removes the rule, the marker and the group, the group only if InterMux created it.
- **Status in the window.** The window header shows "No password prompts" while the mode is on for your user.

### Security

- **Released apps stay under your limits.** Releasing an already running app ("Shift current session" → Release, Reset, or when it exits) returns its processes to their own place in the system's process tree instead of the top level, so the limits set for your user keep applying.
- **Other users' apps are protected.** On a computer with several users, one user can no longer stop, restart, move or replace another user's routed apps, or change the DNS or speed limit of an interface that another user's apps use. Reset by a user only removes that user's things and keeps interfaces that other users still use.
- **Safer helper files.** The helper sets its own file permissions and writes namespace DNS files without following symlinks. Its lock file and runtime folder are only accessible to root.
- **Browser profile folders.** InterMux no longer takes over a folder owned by someone else, and Firefox profile lookup no longer checks paths outside your home.
- **Adoption limit.** At most 20 already-running apps can be shifted per user at a time.

## [2.1.1] — 2026-11-17

### Fixed

- **Resize cursor.** The up/down and left/right resize cursor no longer stays on the New binding, Queue and Bindings boxes after the pointer has passed over a gap. It shows only over the gaps you can drag.
- **WireGuard on older NetworkManager.** Connecting a WireGuard VPN with "Only for apps I route through it" ticked failed on NetworkManager older than 1.42, such as the 1.36 in Ubuntu 22.04. On those versions InterMux now sets only `ipv4.never-default` and `ipv6.never-default`, so the VPN still never becomes the system's default route.
- **DNS check in new namespaces.** The pre-built bundle skipped the check of which DNS servers answer from inside a new namespace, so the servers were used unchecked. The check now runs there too, through the C library's `setns` on older Pythons.

## [2.1.0] — 2026-11-03

### Added

- **New main window.** The window has three sections, and each can be resized by dragging the gaps between them. **New binding** holds the Interface; the Application, with Choose… and recent apps; DNS, with Automatic, Cloudflare, Google, Quad9 or Custom… (Custom… lets you type up to four IPv4 servers); the speed limit down and up in Mbit/s; "Open a separate profile if the app is already running"; and **Add to queue**. **Queue** lists the apps waiting to start. **Start all** asks for your password once for the whole queue, and **Remove** and **Clear** change the list. **Bindings** is a table with one row per interface and the apps routed through it listed under it, with Status, PID, Download, Upload, a small "Last minute" speed graph, Speed limit, DNS and Public IP columns. The buttons under the table follow the selection: for an app, Check public IP, Restart, Stop, Open log, Move to… and Force quit; for a shifted app, Release; for an interface, DNS servers…, Speed limit… and Remove namespace…, plus Check public IP while one of its apps runs. Right-click offers the same actions. The header has Report issue, VPN connections… and Refresh; the footer has Re-add routes, Remove stopped and Reset everything. The palette is a dimmed grey.
- **VPN tunnels.** `tun`, `tap`, `wg` and `ppp` interfaces, and any tunnel recognised by device type, can be bound. The namespace route goes straight into the tunnel, so one app can use the VPN while the system keeps its normal route.
- **VPN connections.** Connect, disconnect and import (WireGuard `.conf`, OpenVPN `.ovpn`) VPN connections through NetworkManager from the **VPN connections…** button in the header. With "Only for apps I route through it" ticked (the default), a VPN connected this way never becomes the system's default route.
- **DNS per interface.** Automatic, a preset (Cloudflare, Google, Quad9) or up to four IPv4 servers, which Custom… in the DNS list lets you type. The servers are chosen when routing an app (`bind --dns`, the DNS list in the New binding form) or changed later (`intermux dns`, the **DNS servers…** button on an interface row). Running apps pick up the change.
- **Speed limits per interface.** Download and upload limits in Mbit/s with `tc`, set in the New binding form (applied by Start all, with one password prompt) or later with the **Speed limit…** button on an interface row (`intermux limit`).
- **Restart and move.** Restart an app in its namespace with the same profile (`intermux restart`, the **Restart** button), or move it to another interface (`intermux move`, **Move to…**); neither closes a copy you run outside InterMux.
- **Remove a namespace.** Stop everything in an interface namespace and remove it with its routes and rules (`intermux remove`, the **Remove namespace…** button).
- **Reconnect.** `intermux reconnect` re-adds routes on demand, as the watcher does on its own. **Re-add routes** in the footer does the same.
- **Recent apps.** The Application field remembers the last 20 routed apps, with their interface and DNS.
- **Status.** `intermux status` lists the DNS, speed limit and traffic since creation of each interface namespace.
- **Window icon.** The GUI window uses the InterMux icon.
- **One-line installer.** `curl -fsSL https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/get/install.sh | sh` installs missing system tools, downloads and verifies the newest Linux release, and installs it; it builds from source where the pre-built bundle does not run. `--uninstall`, `--version`, `--from-source` and `--no-deps` are supported. `get/install.ps1` does the same for the Windows edition (`irm ... | iex`).

### Fixed

- **Opening the browser.** "Open reporting portal", "Open folder" and "Open log" now start the desktop opener detached and with the system's own library path, so packaged builds can open the browser and the GUI no longer reports a failure while a newly started browser is still running. `gio open` is tried when `xdg-open` fails.
- **Name lookups of shifted apps.** Shifting a running app ("Shift current session") no longer cuts off its name lookups. DNS traffic keeps its normal route, so a resolver that is only reachable through another link (for example Tailscale's 100.100.100.100, a LAN router, or a VPN's DNS) keeps working.
- **IPv6 of shifted apps.** IPv6 connections of a shifted app now fail at once instead of hanging for minutes, so apps fall back to IPv4 straight away.
- **Replies to shifted apps.** Replies to a shifted app are no longer dropped on systems with strict reverse-path filtering.
- **firewalld.** When firewalld is running, InterMux adds the link of each namespace to firewalld's trusted zone (runtime only) and removes it again on teardown. firewalld no longer blocks apps bound to interfaces outside its default zone, such as a WireGuard tunnel.

### Changed

- **Reporting portal link.** The Report issue window shows the portal link as a clickable link that can be selected and copied, with a Copy link button and a right-click menu.

Several features in this release were inspired by Exordio's fork, [Exordio/intermux](https://github.com/Exordio/intermux).

## [2.0.1] — 2026-10-13

### Fixed

- **Firefox profiles.** A symlinked Firefox profile root (for example one managed by a dotfile tool) no longer stops InterMux from reading the other roots, such as Snap or Flatpak Firefox.

### Changed

- **Security reporting.** SECURITY.md sends every security report and bug report to the Reportary portal, with the bug-report zip from the GUI or `intermux report`.

## [2.0.0] (Linux)

The Linux edition was rewritten as a Python package. The GUI runs without root, and a small polkit-gated helper makes the network changes.

### Added

- **Package layout.** The code now lives in the `intermux` package, with `python3 -m intermux` and an `intermux` command.
- **Interface discovery.** Interfaces are read from `ip -j` output and classified as Wi-Fi, Ethernet, USB, Bluetooth, mobile or virtual.
- **Per-interface namespaces.** Each bound interface gets a network namespace connected to the host by a veth pair.
- **Policy routing.** Each namespace has its own routing table and rule, so its traffic leaves through the assigned interface.
- **NAT and forwarding.** iptables MASQUERADE and FORWARD rules are added for each subnet. IPv4 forwarding is enabled through `/proc`, and the previous value is restored when the last binding is removed.
- **DNS.** Each namespace gets its own resolv.conf: the interface gateway first, then public resolvers. Host resolvers are not used.
- **Application discovery.** Installed desktop applications are listed from `.desktop` files and can be searched. Entries that cannot be bound show the reason.
- **Firefox profiles.** Firefox can reuse your default profile or use a separate profile per interface. Stale profile locks are removed when Firefox is not running.
- **Running instances.** When an app is already running, InterMux can ask whether to close and reopen it, open a separate profile, or cancel.
- **Privileged helper.** Network changes run in a root helper started through `pkexec` (polkit action `org.intermux.run`). Requests use a versioned JSON protocol and are validated before use.
- **Actions.** Bind, stop an app, kill an app, verify the public IP, show status, tear down idle bindings, and reset everything.
- **State file.** Bindings are stored in `/var/lib/intermux/state.json` under a lock. A corrupt file is moved aside.
- **GUI.** A Tk window with an interface list, an application picker, a bindings table with Verify, Stop and Open log, Teardown idle, Reset everything and Force-quit. Keyboard shortcuts are Enter, Delete and F5.
- **CLI.** Commands for `interfaces`, `apps`, `bind`, `status`, `stop`, `kill`, `verify`, `teardown-idle`, `reset` and `check`.
- **Packaging.** A PyInstaller onedir build, `install.sh` and `uninstall.sh`, a polkit policy, a desktop entry, an icon and AppStream metadata. Starting points for Arch, Debian and Fedora packaging are included and are untested.
- **Continuous integration.** Unit tests on every pull request, an opt-in namespace integration job, and a build workflow that publishes a release tarball with a SHA-256 checksum.
- **Tests.** Unit tests cover subnets, state, command handling, process handling, interface parsing, Firefox handling, desktop entries, the helper protocol and the CLI parser.

- **Automatic cleanup.** The `intermux-watch` systemd service removes a binding's namespace, routes and NAT rules when its last app exits. It does a cheap check each pass and only takes the state lock when something is idle. `install.sh` and the distro packages install it.
- **Chromium-based browsers.** Chromium, Chrome, Brave, Vivaldi, Edge and Opera can be bound. A separate profile gets its own data folder per browser and interface.
- **Report issue.** A GUI button and the `intermux report` command save a bug report zip (app logs and system details, with personal data scrubbed on a best-effort basis) to `~/intermux-reports/`, or open the reporting portal (`--web`, `--out DIR`).

### Changed

- **Minimum Python** is now 3.9 (was 3.6).
- **Unprivileged by default.** Only the helper runs as root. Applications launch as your user.
- **Application logs** are written per binding to `~/.local/state/intermux/logs/` (was `~/.local/share/intermux/intermux.log`).
- **Subnets** come from the `10.200.N.0/24` pool, and routing tables use IDs from `1000 + N`.
- **Forwarding** is set through `/proc/sys/net/ipv4/ip_forward`. The `sysctl` tool is still used inside each namespace for the DNS redirect.
- **Privilege elevation** works from the PyInstaller binary, which re-runs itself instead of calling `python3`.
- **DNS in namespaces.** Each namespace uses its interface's gateway first, then `1.1.1.1` and `9.9.9.9`, instead of the host's resolvers.

### Removed

- **Third-party Python packages.** The runtime uses only the standard library.
- **Legacy code.** The old root-level `core/`, `gui/` and `cli.py` were replaced by the `intermux` package.
- **Manual routing configuration.** The table and priority values in `core/router.py` are gone. They are now derived from the subnet index.

### Fixed

- **Uninstall.** `uninstall.sh` sends its reset straight to the helper. Before, it ran `intermux reset` as root, which the root guard refuses, so uninstalling failed unless `--force` was given.
- **Running-app detection for browsers.** "Close and reopen" and "Force-quit" for one Chromium-based browser no longer match the processes of another (for example Brave no longer matches Chrome). Chrome and Edge launchers (`google-chrome-stable`, `microsoft-edge-stable`) are recognised.
- **Reset.** The CLI and GUI now say when reset kept the routing of apps that are still running.

### Security

- Privileged operations are limited to the helper, which runs only through polkit authorization.
- Requests are validated against a fixed schema, and unknown fields are rejected.
- The environment passed to applications is limited to an allowlist.
- No command is run through a shell.
- **Privilege boundary.** The root helper accepts only validated requests from the calling user.
- **Process scoping.** Actions that stop or find applications now apply only to the intended processes.
- **Firewall and routing scoping.** Firewall and routing changes are limited to InterMux's own subnets, tables and rules.
- **File handling for root.** The helper handles user-owned files more safely when running as root.
- **Install ownership.** Installed files are owned by root and cannot be changed by regular users.
- **Uninstall safety.** The uninstaller removes only what InterMux installed.
- **Report client redirects.** The report client no longer follows redirects blindly.

## Previous Releases

- **1.2.0**: Windows 10 and 11 support (SOCKS5 proxy engine, Phase 1)
- **1.1.0**: Firefox per-interface profiles, policy routing and cross-distro hardening
