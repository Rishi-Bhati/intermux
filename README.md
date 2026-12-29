<div align="center">

# InterMux

**Per-app network routing and split tunneling for Linux — bind individual applications to specific network interfaces.**

[Website](https://intermux.me) · [Documentation](https://intermux.me/docs) · [Use Cases & Guides](https://intermux.me/guides) · [Releases](https://github.com/Rishi-Bhati/intermux/releases)

[![License: MIT](https://img.shields.io/badge/license-MIT-green.svg)](license)
[![Platform: Linux](https://img.shields.io/badge/platform-Linux-orange.svg)](#requirements)
[![Python 3.9+](https://img.shields.io/badge/python-3.9%2B-blue.svg)](https://www.python.org/downloads/)
[![Status: beta](https://img.shields.io/badge/status-beta-yellow.svg)](#limitations)

<br>

<a href="website/public/app-preview/dashboard.webp"><img src="website/public/app-preview/dashboard.webp" width="900" alt="InterMux routes dashboard with apps grouped by connection and shows live traffic and actions for the selected route"></a>

<sub>InterMux 3.0 captured from the Rune desktop app with sample data.</sub>

</div>

InterMux is an open-source **per-app network routing** and **split tunneling** tool for Linux (and, from 3.0, Windows and Android). It lets you choose which network connection each application uses — so you can use **Wi-Fi and Ethernet at the same time**, keep a torrent client on Ethernet or a VPN while your browser uses Wi-Fi, or move video calls onto USB tethering.

Unlike socket-hooking tools such as ForceBindIP or `LD_PRELOAD` shims, InterMux routes applications at the kernel level: each bound app runs inside an isolated Linux network namespace (or is shifted live via cgroup v2 and `nftables` packet marks), while a small polkit-gated helper sets up the networking. Your applications always run as your own user, keeping your profiles and settings intact.

InterMux includes both a desktop GUI and a full CLI. Version 2.2.1 is the stable Linux release. Version 3.0.0-beta.2.1 is a pre-release for Linux and Windows (see [Trying the 3.0 beta](#trying-the-30-beta)). An [Android app](#android) comes with the next 3.0 beta and has no public release yet. See [intermux.me](https://intermux.me) for quick installation and [intermux.me/guides](https://intermux.me/guides) for common setups.

## Common use cases

- **Use Wi-Fi, Ethernet, and phone tethering at the same time (Dual-WAN / Multi-link).** Split heavy downloads, web browsing, and low-latency calls across separate physical connections instead of crowding one default gateway.
- **Per-app VPN split tunneling.** Bind a single application (like a torrent client or work browser) to a WireGuard (`wg`), OpenVPN (`tun`), or `ppp` interface while the rest of your system stays on your direct connection.
- **ForceBindIP alternative for Linux & Windows.** Route multi-process desktop apps (Firefox, Chromium, Electron apps) and already-running sessions without breaking DNS or leaking traffic.
- **Per-interface DNS & bandwidth limiting.** Assign custom DNS presets per namespace and cap upload/download speeds with `tc`.

## Supported platforms

| Platform | Support | Documentation |
|----------|---------|---------------|
| Linux (kernel with network namespaces, systemd) | Stable release 2.2.1; pre-release 3.0.0-beta.2.1. Network namespaces, policy routing and a polkit-gated helper. | This README |
| Windows 10 / 11 (x64) | 3.0.0-beta.2.1 pre-release: `InterMux.exe`, which installs the InterMux Engine background service with a Wintun adapter. From 3.0 on it replaces the earlier edition, which used a local SOCKS5 proxy per interface. | [Trying the 3.0 beta](#trying-the-30-beta); building it: [windows/README.md](windows/README.md) |
| Android 10 or newer (arm64) | No public release yet. It comes with the next 3.0 beta. No root: it uses Android's VPN feature on the phone itself. | [Android](#android); building it: [android/README.md](android/README.md) |

## What it does

- **Bind an application to an interface.** In 3.0, use **+ Route an app** on the network's card. In the 2.2.1 Tk window, pick an interface and an application in the New binding form, then start it. The application starts with all its traffic going through that interface.
- **Route a running app.** In 2.2.1, if the application is already open, choose "Shift current session" in the prompt instead of restarting it. InterMux moves the running copy onto the chosen interface without closing it. In 3.0, a running app can be moved without restarting it; see [New in 3.0](#new-in-30).
- **See every connection and app.** In 3.0 each network is a card with its apps on it. In 2.2.1 the Bindings table has one row per interface, with the apps routed through it listed under it. Each 2.2.1 row shows its status, PID, download and upload speed, a graph of the last minute, its speed limit, DNS and public IP.
- **See the status.** The network cards (3.0) or Bindings table (2.2.1) and `intermux status` show every binding and every routed running app. `intermux status` also shows the DNS, bandwidth limit and traffic of each interface namespace.
- **Tune each connection.** For an interface, set its DNS servers, set a speed limit, or remove its namespace with everything in it. For an app, restart it, move it to another interface, or stop it.
- **Verify the exit IP.** InterMux asks a public IP service which address it sees from inside a given interface.
- **Clean up automatically.** When the last process of a bound application exits, a background watcher removes the plumbing for that binding.

### New in 3.0

3.0.0-beta.2.1 has the same features on Linux and Windows, unless noted. What is finished but not released yet is under [Coming in the next 3.0 beta](#coming-in-the-next-30-beta).

- **Saved routes** survive closing the window, restarts and reboots. A saved app that is not running shows as Not running, with a **Start** button.
- **Auto-restore** is a Settings switch, on by default. While a route's network is away, its apps' traffic is paused (it is never sent through another network) and the network shows "Waiting for <network>". When the same network comes back, the route is re-applied within seconds. The same Wi-Fi network on a renamed or replaced adapter takes the route over. With the switch off, routes are removed when their network goes away.
- **Optional: route outside starts.** A switch routes saved apps even when they are started outside InterMux.
- **Remove route** in one click: the app keeps running on the default network. Undo or Ctrl+Z restores the route, and Settings has a Recently removed list.
- **Drag and drop.** Drag an app onto another network card to move it, or onto the **Default network** zone to remove its route. Drag an app icon onto InterMux to route it: from the application menu, the task manager, the desktop or the file manager on Linux, or from Explorer, the desktop or the Start menu on Windows. Drop it on a network card to route it through that network, or anywhere else in the window to choose the network. This works on Wayland too (tested on KDE Plasma), as well as X11 and Windows.
- **Move a running app without restarting it.** On Linux this works only when the app is alone in its route; otherwise use Close and reopen.
- **Window.** The 3.0 window has the original card layout: network cards with their apps, a Details panel, "+ Route an app", and the Launch queue and VPN pages. Each app's status shows on its card, and its actions are in Details. Undo is in the status line at the bottom instead of most confirmations, and keyboard shortcuts still work.
- **Settings page.** Saved routes switches, Recently removed (with Restore and Forget), Passwordless (Linux), Recovery (Re-apply saved routes and Reset everything), Diagnostics with the last report, and About (the version, the platform and, on Windows, whether the engine runs).
- **Update notices.** InterMux says when a newer version is published and shows how to update it. It installs nothing by itself. Settings → Updates turns the check off.
- The "already running" choice is remembered per app.
- Networks are titled by their Wi-Fi name, and the window remembers its layout.
- **VPN page** (Linux): it manages NetworkManager connections. On Windows, connect the VPN with its own app; its adapter then shows up as a network.
- Carried over from 3.0.0-beta.1, on Linux: the background daemon `intermuxd`, which runs as your user and is started by systemd when the tray or the window needs it; the tray icon, shown as "InterMux tray" in the application menu; and the `intermux events` command.

### Coming in the next 3.0 beta

These are in the source code, but not in 3.0.0-beta.2.1:

- **Android app.** See [Android](#android).
- **Tray icon on Windows.** `InterMux.exe` can show an icon in the notification area, with the same menu as the Linux tray: your networks with their speed, your routed apps with Restart and Stop (Release for an app that was routed while it ran), and speed limits. It tells you when a network with your apps goes away or comes back, and when a routed app closes. Open **InterMux tray** from the Start menu. **Start at sign-in** in its menu is off until you turn it on.
- **Move to in the tray (Linux and Windows).** Each routed app lists the available networks and **Default network**. Pick one to move the app. If InterMux has to ask how to move a running app, its window opens with that question, and nothing changes until you answer. **Default network** takes the app off its route and leaves it running.
- **Reconnect open connections when moving an app** is a Settings switch, on by default. When an app moves to another network, its open connections end and the app reconnects on the new network. Turn it off to keep downloads and SSH sessions going on the old network until they close.

## Features

- Per-application binding through one network namespace per interface (veth pair, NAT, policy routing).
- VPN tunnels (`tun`, `tap`, `wg`, `ppp`) can be bound: one app can use the VPN while the rest of the system does not. VPN connections can be connected, disconnected and imported from the window (Linux, with NetworkManager).
- DNS inside each namespace is kept on that namespace's own resolvers, even if the host rewrites `/etc/resolv.conf`. The resolvers are picked automatically, from a preset (Cloudflare, Google, Quad9), or typed in with Custom… (up to four IPv4 servers). They can be changed while apps run.
- Bandwidth limits per interface namespace (download and upload, Mbit/s) with `tc`.
- Live traffic rates, read from the kernel's interface counters without root: per interface, and per namespace for the apps InterMux started on it. Shifted apps are counted in their interface's figure.
- Routing of an already running application through a cgroup v2 group and nftables packet marks, without restarting it.
- Desktop application list read from `.desktop` entries (system, user, Flatpak and Snap export directories), plus free-form names or paths.
- Special handling for Firefox and for the Chromium family (Chromium, Chrome, Brave, Vivaldi, Edge, Opera) to open a separate profile or close and reopen the browser.
- Route apps from the dashboard, launch a batch with one password prompt (the Queue in 2.2.1, the **Launch queue** page in 3.0), and inspect traffic, DNS, and speed limits by interface. InterMux remembers recently routed apps and their DNS settings.
- Full command line for scripting (`bind`, `status`, `stop`, `kill`, `restart`, `move`, `verify`, `dns`, `limit`, `remove`, `reconnect`, `adopt`, `release`, `teardown-idle`, `reset`, `interfaces`, `apps`, `check`, `report`).
- Dependency check (`intermux check`) with a package-manager-specific install hint for each missing tool.
- Bug report zip written to your own disk; nothing is uploaded automatically.
- Privilege split: the GUI and CLI never run root commands themselves. See [Security model](#security-model).

## Requirements

- Linux with network namespaces and `systemd` (the routing watcher is a systemd service).
- cgroup v2, only needed to route an already running app.
- Python 3.9 or newer with `tkinter` for the GUI (only needed when you build from source; the release bundle includes its own).
- Tools:

| Tool | Package role | Required |
|------|--------------|----------|
| `ip` | iproute2 | Yes |
| `iptables` (or iptables-nft) | NAT for namespaces | Yes |
| `sysctl` | procps; DNS redirect inside namespaces | Yes |
| `runuser` | util-linux; launches apps as your user | Yes |
| `pkexec` | polkit; privilege prompt | Yes |
| `nft` | nftables; routing a running app and ending open connections when an app moves | Yes |
| `conntrack` | conntrack-tools; forgets the old connection entries when an app moves | Optional |
| `curl` | public IP verification | Optional |
| `tc` | iproute2 (`iproute-tc` on Fedora); bandwidth limits | Optional |
| `xdg-open` | xdg-utils; opening links and folders | Optional |

Run `intermux check` to see what is missing on your system.

### Package names by distribution

Names are taken from the files in `packaging/` and from the hints printed by `install.sh` and `intermux check`.

| Distribution | Runtime packages | Optional | Extra for building from source |
|--------------|------------------|----------|--------------------------------|
| Arch | `iproute2 iptables nftables polkit util-linux procps-ng xdg-utils tk mpdecimal hicolor-icon-theme` | `curl conntrack-tools` | `pyinstaller` from the AUR for the PKGBUILD |
| Debian / Ubuntu | `iproute2 iptables nftables pkexec` (or `policykit-1`) `util-linux procps xdg-utils python3-tk` | `curl conntrack` | `python3-tk python3-venv` |
| Fedora | `iproute iptables-nft nftables polkit util-linux procps-ng xdg-utils hicolor-icon-theme` | `curl conntrack-tools` | `python3-tkinter` |
| openSUSE | `iproute2 iptables nftables procps util-linux polkit xdg-utils` | `curl conntrack-tools` | `python3-tk` |

There is no openSUSE package recipe in `packaging/`; the openSUSE names come from `install.sh`.

## Installation

### Quick install

```bash
curl -fsSL https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/get/install.sh | sh
```

Run it as your normal user; it asks for your password through `sudo`. It installs any missing system tools with your package manager, downloads the newest release, checks its SHA-256 and installs it. On systems the pre-built bundle does not support (aarch64, glibc older than 2.35, musl) it builds from the tagged source instead. Run the same command again to update. Options go after `sh -s --`:

```bash
curl -fsSL https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/get/install.sh | sh -s -- --passwordless
curl -fsSL https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/get/install.sh | sh -s -- --uninstall
curl -fsSL https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/get/install.sh | sh -s -- --version 2.0.1
```

`--passwordless` turns on the opt-in mode that skips the password prompt; see [The password prompt](#the-password-prompt).

`--from-source` forces a source build and `--no-deps` skips installing system packages. Without curl, use `wget -qO- <same URL> | sh`. See [`get/README.md`](get/README.md) for details, including the Windows installer.

The steps below do the same thing by hand.

The bundle is installed system-wide under `/usr/lib/intermux`, with a launcher at `/usr/bin/intermux`, a polkit policy, a desktop entry and the `intermux-watch.service` systemd unit.

### Pre-built release

Download `intermux-linux-x86_64.tar.gz` and its `.sha256` file from the [GitHub releases](https://github.com/Rishi-Bhati/intermux/releases), check the checksum, then extract it as root so the files are root-owned and run the installer:

```bash
sha256sum -c intermux-linux-x86_64.tar.gz.sha256
sudo tar -xzf intermux-linux-x86_64.tar.gz
cd <extracted directory>
sudo ./install.sh
```

The installed bundle runs as root through polkit, so `install.sh` refuses a bundle that a normal user can write to. It also checks the bundle against `dist/intermux.sha256`. The `--allow-local-bundle` and `--bundle-sha256 HEX` options exist for reviewed local bundles.

The bundle is built on Ubuntu 22.04 and needs **glibc 2.35 or newer** (Ubuntu 22.04+, Debian 12+, Fedora 36+, Arch). It does not run on Debian 11, Ubuntu 20.04, RHEL/Rocky/Alma 8 or 9, or musl systems such as Alpine. On those, install from source.

### From source

```bash
git clone https://github.com/Rishi-Bhati/intermux.git
cd intermux
sudo ./install.sh
```

Without a `dist/` directory, `install.sh` builds the PyInstaller bundle as your own user (`$SUDO_USER`) in a temporary virtualenv, copies the result to a root-owned staging directory, and then installs it. It needs `python3`, the `venv` module and `tkinter`. If it cannot find a needed tool it prints an install command for your distribution. Re-running the script is safe.

Rune is the default desktop interface. It builds separately from the daemon and tray. It needs Rust 1.100.0, `pkg-config`, Wayland and XKB development libraries, and access to the locked Cargo dependencies. On Ubuntu 22.04, install `libwayland-dev` and `libxkbcommon-dev`. At runtime, use `libxkbcommon0`, the Vulkan loader (`libvulkan1`), and a Vulkan driver for your GPU or the software driver in `mesa-vulkan-drivers`. Wayland sessions also need the Wayland client library. If the Rune build fails, the source install still completes and uses the Tk interface. When Cargo is present, `install.sh` builds Rune by default, which fetches about 150 MB of crates and compiles for several minutes. Pass `--no-rune` (or set `INTERMUX_BUILD_RUNE=0`) to skip it.

For a checkout without an installation, build the preview with `cargo +1.100.0 build --locked --manifest-path rust/intermux-ui/Cargo.toml`, then run `python3 -m intermux` from the checkout. The launcher looks for the native binary in the crate's default Cargo target directory. The Python bridge runs as your own user. Installing InterMux is still required for polkit to find its system helper.

### Distribution packages

Recipes exist in the repository, but they are starting points that have not been published to any repository. Build them on the target distribution.

| Distribution | Location | Notes |
|--------------|----------|-------|
| Arch | `packaging/arch/PKGBUILD` | Builds with `makepkg`; needs `pyinstaller` from the AUR. Not published to the AUR yet. Update `sha256sums` (`updpkgsums`) for each release. |
| Debian / Ubuntu | `packaging/debian/` | Standard `debian/` directory (control, rules, postinst). |
| Fedora | `packaging/fedora/intermux.spec` | Needs `python3-pyinstaller` at build time, so it is only buildable from a COPR or private repository that provides it. |

Every recipe builds Rune by default through `packaging/linux/build-ui.sh`, with the same build requirements as above. If Rune can't be built (for example, the distribution's Rust is older than 1.100), the package still builds and uses the Tk interface. Set `INTERMUX_BUILD_RUNE=0` for `makepkg` or `dpkg-buildpackage` (or use `rpmbuild --without rune`) to build without Rune, or `INTERMUX_BUILD_RUNE=1` to make a failed Rune build fatal. The Arch and Fedora recipes point at the 3.0.0-beta.2.1 tag, which has `rust/intermux-ui`, so they build Rune from source. For an offline build, prepare a local Cargo cache or vendor the locked dependencies before entering the build environment.

### Uninstall

```bash
curl -fsSL https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/get/install.sh | sh -s -- --uninstall
sudo ./uninstall.sh          # from the source or release directory
sudo ./uninstall.sh --force  # remove files even if the reset step fails
```

The script stops the watcher, resets all bindings and stops the running bound apps, removes the installed files, and removes state and runtime data. With `--force` the files are removed even if the reset fails, which can leave namespaces and NAT rules behind.

### Trying the 3.0 beta

Version 3.0.0-beta.2.1 (2026-12-06) is a pre-release for testing. It is published as one GitHub release, [linux-v3.0.0-beta.2.1](https://github.com/Rishi-Bhati/intermux/releases/tag/linux-v3.0.0-beta.2.1), which carries the Linux tarball `intermux-linux-x86_64.tar.gz` and the Windows app `InterMux.exe`. Linux and Windows have the same features in 3.0. Version 2.2.1 remains the stable Linux release. The new features are listed under [New in 3.0](#new-in-30).

#### Linux

Install the beta with:

```bash
curl -fsSL https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/get/install.sh | sh -s -- --version 3.0.0-beta.2.1
```

To go back to 2.2.1, run the same command with `--version 2.2.1`. The one-line installer never installs a pre-release unless `--version` names it.

#### Windows (3.0.0-beta.2.1)

Windows 10 or 11, x64.

- Download `InterMux.exe` from the [release](https://github.com/Rishi-Bhati/intermux/releases/tag/linux-v3.0.0-beta.2.1). It is a single file and needs no installer.
- Run it, click **Set up InterMux** and accept the administrator prompt once. This installs a background service, InterMux Engine, which captures traffic with a Wintun adapter.
- The exe is not code-signed yet, so SmartScreen warns. Choose **More info**, then **Run anyway**.
- Uninstall from **Settings → Apps → InterMux**.
- For logs and reports, see [Troubleshooting](#troubleshooting).

## Android

The Android app has no public release yet. It comes with the next 3.0 beta. Until then you can only build it from source; see [android/README.md](android/README.md).

It needs Android 10 or newer and a 64-bit ARM phone or tablet. It does not need root. InterMux sets up a VPN on the phone itself, and only the apps you route go into it. There is no VPN server: InterMux sends each app's traffic straight out through the network you chose. All other apps keep their normal connection.

What it does:

- **Route apps** through Wi-Fi, mobile data, or Ethernet when an adapter is connected. Different apps can use different networks at the same time.
- **The same routes as on the desktop.** Saved routes, auto-restore, Undo, Recently removed, moving an app without closing it, and DNS and a speed limit for each network. While an app's network is away, its traffic is paused. It is not sent through another network.
- **SIM routing.** On a dual-SIM phone each SIM can be its own network, for example "SIM 2 · carrier". Tap **Show SIM names** and allow the phone permission to see them. Android gives apps mobile data only on the SIM that is set for mobile data. Apps routed to the other SIM wait until you switch it in Android's settings.
- **Home-screen widgets.** The **Network board** shows which network each routed app uses. The **App switch** moves one app with a tap. On dual-SIM phones, **Data SIM** shows which SIM carries mobile data. There are also shortcuts that open an app through a chosen network, and a Quick Settings tile.
- **Two looks.** The InterMux look of the desktop window, or Material You, which takes its colours from your wallpaper on Android 12 and newer. Choose it in **Settings → Appearance**.

What Android does not allow, compared with the desktop:

- **One VPN at a time.** InterMux and another VPN app cannot run together, and an app cannot be routed through another VPN. If another VPN takes over, InterMux turns off and says so.
- **No control over other apps.** InterMux can open an app, but it cannot stop or restart it.
- **DNS is not always per app.** Android often looks names up for an app without telling InterMux which app asked. When all routed apps use the same network, those lookups go through it. When they use different networks, the lookups go through the default network. The traffic itself still follows each app's route.
- **Pings** get a reply only while all routed apps use the same network and none of them is waiting.
- **Local devices.** An address in a connected network's own range, such as a printer on your Wi-Fi, is reached through that network, also when the app is routed elsewhere. Multicast and broadcast traffic from routed apps is dropped, so an app may not find devices such as a TV by itself.
- **Block connections without VPN.** Leave this Android setting off. With it on, [Android blocks every app that is not in the VPN](https://developer.android.com/develop/connectivity/vpn), so only routed apps have a connection. Without any routes the whole phone is cut off.

## Usage

### GUI

Start InterMux from your application menu, or run `intermux` in a terminal (no command opens the GUI). Do not run it as root.

In 3.0, the Rune window (the default UI) has the original card layout. Each network is a card with the apps routed through it, and each app shows its status on its card. Select an app to see its actions in the **Details** panel, and use **+ Route an app** to add an app to a network. The window also has **Launch queue** and **VPN** pages. **Settings** holds Saved routes, Recently removed, Passwordless (Linux), Recovery, Diagnostics, Updates and About.

The Rune window opens on the network cards. Use the **VPN** page to manage VPN profiles (Linux). Tk is the fallback: builds without Rune, including the 3.0.0-beta.1 tag, open the Tk interface. If Rune exits before it shows its first frame (no display, a Vulkan or driver error, or a crash), the launcher falls back to Tk. On a laptop with an AMD or Intel GPU driving the display and an NVIDIA GPU beside it, the launcher also opens Tk when the display GPU has no Vulkan driver, because Rune would otherwise keep the NVIDIA GPU awake. Install your distribution's Mesa Vulkan driver (`mesa-vulkan-drivers`, `vulkan-radeon` or `vulkan-intel`) to use Rune there. To choose Tk explicitly, run `INTERMUX_GUI=tk intermux` after closing any existing InterMux window. Use `INTERMUX_GUI=rune intermux` to surface native startup errors.

### Tk interface in the stable release

The window has three sections: **New binding**, **Queue** and **Bindings**. Drag the gaps between them to resize them.

| Element | What it does |
|---------|--------------|
| **New binding** | Choose the **Interface**, then the **Application**: type a name or path, pick a recent one, or use **Choose…** to pick from the installed applications. **DNS** offers Automatic, Cloudflare, Google, Quad9 and **Custom…**, which lets you type up to four IPv4 servers. **Speed limit** sets the download and upload speed in Mbit/s. **Add to queue** puts the application in the queue. |
| **Queue** | The applications waiting to start, with their interface, DNS, speed limit and what to do if the application is already running. **Start all** starts the whole queue and asks for your password once. **Remove** and **Clear** change the list. |
| **Bindings** | One row per interface, with the apps routed through it listed under it. Columns: Status, PID, Download, Upload, a "Last minute" graph, Speed limit, DNS and Public IP. |
| **Buttons under Bindings** | They follow the selected row. For an app: **Check public IP**, **Restart**, **Stop**, **Open log**, **Move to…** and **Force quit**. For a shifted app: **Release**. For an interface: **DNS servers…**, **Speed limit…** and **Remove namespace…**, and **Check public IP** while one of its apps runs. Right-click a row for the same actions. |
| **VPN connections…** | Connect or disconnect NetworkManager VPN connections, or import a WireGuard (`.conf`) or OpenVPN (`.ovpn`) file. With "Only for apps I route through it" ticked (the default), a VPN connected here only carries the apps you route through it; the rest of the system keeps its normal route. |
| **Refresh** | Reads the state again now. |
| **Report issue** | Opens the bug report dialog (see [Troubleshooting](#troubleshooting)). |
| **Re-add routes** | Re-adds the routes of interfaces that are back, as `intermux reconnect` does. |
| **Remove stopped** | Removes the plumbing of bindings that have no running application. |
| **Reset everything** | Removes everything InterMux created. It asks whether to also close the applications running through InterMux. |

Tick "Open a separate profile if the app is already running" in the New binding form to start a second copy with its own profile instead of being asked. Otherwise, when you press **Start all** for an application that is already running, InterMux asks what to do: close and reopen it, open a separate profile, **Shift current session**, or cancel. Shift routes the running copy through the interface without restarting it.

### Command line

Run `intermux --help` or `intermux <command> --help` for details. The CLI refuses to run as root.

| Command | Purpose | Example |
|---------|---------|---------|
| `interfaces [--all]` | List network interfaces (`--all` includes ones that cannot be bound). | `intermux interfaces` |
| `apps [--search TEXT]` | List desktop applications. | `intermux apps --search fire` |
| `bind --app APP --iface IF [--separate-profile \| --close-existing] [--dns SERVERS]` | Run an application inside a namespace bound to an interface, optionally with chosen DNS (`auto`, `cloudflare`, `google`, `quad9` or addresses). | `intermux bind --app firefox --iface wlan0 --dns quad9` |
| `status` | Show bindings, and the DNS, bandwidth limit and traffic of each interface namespace. | `intermux status` |
| `restart --app APP --iface IF` | Restart an application in its namespace with the same profile. | `intermux restart --app firefox --iface wlan0` |
| `move --app APP --iface IF --to IF` | Move a bound application to another interface (it restarts there). | `intermux move --app firefox --iface wlan0 --to wg0` |
| `dns --iface IF SERVERS` | Change the DNS servers of an interface namespace; running apps pick it up. | `intermux dns --iface wlan0 1.1.1.1,9.9.9.9` |
| `limit --iface IF [--down MBIT] [--up MBIT]` | Limit the bandwidth of an interface namespace; without values the limit is removed. | `intermux limit --iface wlan0 --down 20 --up 5` |
| `remove --iface IF [--yes]` | Stop everything in an interface namespace and remove it. | `intermux remove --iface wlan0` |
| `reconnect` | Re-add the routes of namespaces whose interface is back (the watcher also does this on its own). | `intermux reconnect` |
| `stop --app APP --iface IF` | Stop the application bound to an interface. | `intermux stop --app firefox --iface wlan0` |
| `kill --app APP [--force]` | Stop every host instance of an application (`--force` sends SIGKILL to survivors). | `intermux kill --app firefox` |
| `verify --iface IF` | Print the public IP seen from an interface namespace. | `intermux verify --iface wlan0` |
| `adopt --app APP --iface IF` | Route an already running application through an interface. | `intermux adopt --app firefox --iface eth0` |
| `release ID` | Stop routing an adopted application. The ID is shown by `adopt` and `status`. | `intermux release <ID>` |
| `teardown-idle` | Remove plumbing of bindings with no running applications. | `intermux teardown-idle` |
| `reset [--kill-apps] [--yes]` | Remove everything InterMux created. | `intermux reset --kill-apps --yes` |
| `check` | Report missing dependencies. | `intermux check` |
| `update [--check]` | Say whether a newer InterMux is published, and how to get it. Installs nothing. | `intermux update --check` |
| `report [--web] [--out DIR]` | Save a bug report zip (default folder `~/intermux-reports`), or open the reporting portal with `--web`. | `intermux report` |
| `newsletter` | Print the page where you can sign up for an email about new versions. | `intermux newsletter` |
| `passwordless on [--user NAME]` | Turn on the opt-in mode that skips the password prompt for members of the `intermux` group (needs sudo). | `sudo intermux passwordless on` |
| `passwordless off [--user NAME \| --all]` | Turn that mode off for one user, or for everyone (needs sudo). | `sudo intermux passwordless off --all` |
| `passwordless status [--json]` | Show whether the password prompt is off for you. | `intermux passwordless status` |

`helper` and `watch` also exist, but they are internal commands used by the installed services and are not meant for direct use.

### The password prompt

Network changes need root. InterMux asks polkit (`pkexec`) to run its helper, and polkit shows a password dialog. The prompt appears once per **Start all** batch, not once per application. By default the policy requires administrator authentication each time; the authorization is not cached.

#### Don't ask for my password (opt-in)

You can turn the prompt off for your own user. Passwordless mode adds you to a group called `intermux` and installs a polkit rule that lets members of that group run the InterMux helper without a password. It works only from a local, active session: over SSH, or from another session that is not active, you still get the prompt. The change takes effect at once, with no need to log in again, and the "No password prompts" checkbox in the window header is ticked while it is on for you.

```bash
sudo intermux passwordless on                # for the user who ran sudo
sudo intermux passwordless on --user NAME    # for another user
sudo intermux passwordless off               # turn it off again (add --all for everyone)
intermux passwordless status                 # shows whether it is on for you
```

You can also tick or untick **No password prompts** in the window header. Changing it always asks for an administrator password, even while the mode is on, and it changes the setting only for your own user.

The trade-off: any program running as you can then make InterMux changes without asking, such as binding an app or changing its DNS. It does not get root, and it cannot change this setting: that needs sudo or the administrator password.

The installers ask once after installing: "Don't ask for your password for InterMux? [y/N]". The default is no. To answer in advance, pass `--passwordless` or `--no-passwordless` to `install.sh` (for example `sudo ./install.sh --passwordless`) or to the one-line installer. Uninstalling InterMux, or removing its package, turns the mode off and removes the rule and the group (the group only if InterMux created it).

## How it works

1. **Namespace per interface.** Each bound interface gets its own network namespace (`ns_<8 hex>`) connected to the host by a veth pair on a `10.200.N.0/24` subnet.
2. **NAT and policy routing.** The host forwards and masquerades the namespace's traffic out of the chosen interface. A dedicated routing table and `ip rule` entry send that subnet's traffic through that interface. When firewalld is running, the host end of the namespace's link is also added to its trusted zone while the namespace exists (runtime only).
3. **DNS in each namespace.** Each namespace has its own `resolv.conf`: the servers you chose, or by default the interface's gateway first, then public resolvers. IPv4 DNS sent to any other address is also redirected to the namespace's resolvers, so a host that rewrites `/etc/resolv.conf` does not break it.
4. **Root helper through polkit.** The GUI and CLI send one JSON request to `intermux helper`, started with `pkexec`. The helper makes the network changes and starts the application as you with `runuser`.
5. **Watcher.** `intermux-watch.service` runs as root under systemd. It removes bindings whose namespace has no processes left and re-adds routes that the kernel dropped (for example after a link flap).
6. **Bandwidth limits.** A token bucket filter (`tc qdisc ... tbf`) shapes the host end of the veth pair for download and the namespace end for upload, so a limit covers every app on that interface together.
7. **VPN tunnels.** A tunnel such as WireGuard has no gateway, so the namespace's default route goes straight into it (`dev wg0`). The unreachable fallback keeps the app offline, rather than on the normal route, while the tunnel is down.
8. **Traffic counters.** The GUI reads `/sys/class/net/*/statistics` once a second, as your user. A namespace's traffic is read from the host end of its veth pair, which everything it sends or receives passes through.
9. **Routing a running app.** InterMux moves the application's processes into a cgroup v2 group. An nftables rule marks packets from that cgroup, a `fwmark` policy rule sends marked packets to a per-interface routing table, and they are masqueraded on that interface. IPv6 for the group is rejected, so it cannot leak around the chosen interface and apps fall back to IPv4. DNS (port 53) is not marked, so name lookups use the normal route.

State is kept in `/var/lib/intermux/state.json`.

## Security model

The full policy, including how to report a vulnerability, is in [SECURITY.md](SECURITY.md). In summary:

- The GUI and CLI run as your user and never run root commands themselves.
- Network changes are made by a helper started with `pkexec`. Polkit action `org.intermux.run` requires administrator authentication for every use, unless you turn on passwordless mode (see [The password prompt](#the-password-prompt)).
- As root, the binary refuses every command except `helper`, `watch` and `passwordless`. It refuses `watch` when started through `pkexec`, and refuses `passwordless` through `pkexec` unless it came through the `org.intermux.passwordless` action (`/usr/lib/intermux/intermux-passwordless`), which always requires administrator authentication.
- The helper checks each request: JSON of at most 1 MiB, known keys and actions only, a strict interface-name pattern, absolute application paths, and an allowlist of environment variables.
- No shell is used. Every external command is an argument list.
- Applications run as the invoking user (`runuser -u <you>` with a clean environment), never as root.
- A namespace isolates routing, not the application. A bound app can still read your files, so do not bind software you do not trust.

Passwordless mode is off by default. When it is on, any program running as you can make InterMux changes without a password, so it is a real trade-off. [SECURITY.md](SECURITY.md) lists what it allows, what it does not allow, the files it installs and how to turn it off.

## Limitations

- **Flatpak apps cannot be bound.** They run in their own sandbox; InterMux marks them as not bindable.
- **Snap and Flatpak Firefox.** Opening a separate Firefox profile uses a profile directory that a Snap- or Flatpak-confined Firefox may not be able to read.
- **Connections opened before a shift.** With **Reconnect open connections when moving an app** on (Settings, on by default), a shift, a move without restarting, a route taken off an app and the watcher's retarget or wait all end the app's open connections: TCP is reset (`ss -K`) and UDP/QUIC gets an ICMP port unreachable for a short window (2 minutes, only for the flows that were open), so the app reconnects on the new network. Turn the setting off to keep downloads and SSH sessions going on the old network until they close; they then stay on the old route until they reconnect.
- **DNS in a routed running app.** Name lookups of an app routed with "Shift current session" use the system's normal route, not the chosen interface, so resolvers that only another link reaches keep working. The app's other traffic uses the chosen interface.
- **Traffic is per interface namespace.** All apps bound to one interface share one namespace, so their DNS and bandwidth limit are shared too, and the speed on an app row is the namespace's speed. A shifted app has no counter of its own; its traffic is part of its interface's speed.
- **A shifted app on an interface that went down.** Its new connections wait for a timeout instead of failing at once. Nothing leaks onto another interface.
- **src_valid_mark stays on.** InterMux turns on `src_valid_mark` for an interface when it routes a running app through it, and leaves it on. It only lets the reverse-path filter use packet marks.
- **Moving an app restarts it.** This applies to 2.2.1. A namespace's routing belongs to its interface, so InterMux moves a bound app by starting it again on the new connection. To move an app without restarting it, use "Shift current session". In 3.0 a running app can be moved without restarting it; on Linux this works only when the app is alone in its route, otherwise use Close and reopen.
- **Shared public IP.** Two interfaces can still show the same public IP when they use the same upstream connection.
- **cgroup v2 is required** to route a running app (InterMux reports `cgroup v2 is required to route a running app` otherwise). Routing a running app also needs `nft`.
- **glibc 2.35 or newer** is needed for the pre-built bundle.
- **(3.0 Windows) DNS Client names.** Apps that resolve names through the Windows DNS Client service use the default network's DNS even when routed.
- **Status.** This is beta software and it changes system networking. Try it on a machine where you can recover from a mistake.

## Troubleshooting

- **Logs (Linux).** Each binding writes a log under `~/.local/state/intermux/logs`. The **Open log** button opens it.
- **Logs (Windows, 3.0).** The app writes `%LOCALAPPDATA%\InterMux\logs\bridge.log`. The engine writes `C:\ProgramData\InterMux\logs\engine.log`. Only administrators can read `engine.log`: open Notepad with **Run as administrator** and open the file from there. You rarely need to, because a report contains its last part. Do not click **Continue** when Explorer asks for permission to open that folder: Windows then gives your account rights to it and everything in it, and InterMux moves such a folder aside and starts with a new, empty one.
- **Reports (Windows, 3.0).** **Save report** in **Settings → Diagnostics** writes a zip to `%LOCALAPPDATA%\InterMux\reports`. It holds the logs of the app, of the engine and of setup, and the state of your routes and networks. When a file is missing, for example because the engine does not run, `left-out.txt` in the zip says which one and why.
- **Logs and reports (Android).** **Settings → Diagnostics** has **Share report** and **Share log**. The files stay on the phone until you share them.
- **Bug report (Linux).** Use the **Report issue** button in the GUI, or run `intermux report`. This writes a zip to `~/intermux-reports` (change with `--out DIR`). Nothing is uploaded; you attach the zip yourself. `intermux report --web` opens the reporting portal.
- **What a report contains.** On every system InterMux takes out names, addresses, network names, account identifiers and tokens before it writes a report or shares a log, and puts placeholders there. Apps, adapter names and log lines stay, so look through it before you share it. [SECURITY.md](SECURITY.md#reporting-a-vulnerability) has the full list.
- **Debug output.** Run the CLI with `INTERMUX_DEBUG=1`, for example `INTERMUX_DEBUG=1 intermux status`, to send debug logging to stderr.
- **Missing tools.** Run `intermux check`. The GUI also shows a banner when a required tool is missing.
- **Watcher not running.** Applications still work, but idle bindings are not cleaned up automatically. Check it with:

  ```bash
  sudo systemctl status intermux-watch.service
  sudo systemctl enable --now intermux-watch.service
  ```

  On a system without systemd the watcher is not started by `install.sh`. You can run `intermux teardown-idle` by hand.
- **Something is stuck.** Press **Reset everything** in the GUI, or run `intermux reset` (add `--kill-apps` to also stop the bound applications). `sudo ./uninstall.sh` also resets before removing files.

## Project layout

```
intermux/
  cli.py, engine.py, config.py, state.py   command line, orchestration, constants, state file
  watch.py, report.py, bugreport.py        watcher, report data, bug report zip
  updates.py                               update notices (the update file is update.json)
  apps/        desktop entries, Firefox and Chromium handling, app path resolution
  helper/      protocol, root helper server, unprivileged client
  gui_bridge.py  unprivileged Rune desktop backend over standard input and output
  system/      namespaces, firewall, routing, running-app adoption, deps, safe file operations
  dnsconf.py   DNS presets and validation
  ui/          Tk GUI (main window, dialogs, graphs, picker, history, VPN and report dialogs, theme, worker)
rust/          the Linux daemon (intermuxd), the Linux tray and code shared with the Windows tray
rust/intermux-ui/  Rune desktop interface (the default UI), and InterMux.exe on Windows
android/       Android app (Kotlin)
get/           one-line installers (install.sh for Linux, install.ps1 for Windows)
packaging/
  linux/       polkit policy, desktop entry, icon, metainfo, systemd unit and preset
  arch/ debian/ fedora/   distribution packaging starting points
tests/         unit tests and an optional root integration test
windows/engine/  Go engine for Windows and Android
scripts/       build and end-to-end test scripts for Windows and Android
install.sh, uninstall.sh, intermux_linux.spec
SECURITY.md, CONTRIBUTING.md, CHANGELOG.md, license
promo/video/   source of the demo video (an HTML animation rendered with headless Chromium)
```

## Contributing

Contributions are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md). Run the unit tests with:

```bash
python3 -m unittest discover -s tests -t . -v
```

The namespace integration test changes networking on the machine it runs on, so it needs root and is skipped by default. Run it only in a virtual machine or other disposable system; see CONTRIBUTING.md for the command.

To report a security problem, follow [SECURITY.md](SECURITY.md) and do not open a public issue.

## Acknowledgements

Some features in 2.1.0 were inspired by Exordio's fork, [Exordio/intermux](https://github.com/Exordio/intermux).

## License

MIT. See the [license](license) file.
