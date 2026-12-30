# Security Policy

## Supported Versions

| Version | Supported |
|---------|-----------|
| 3.0.x (Linux, Windows and Android) | Yes |
| 2.2.x (Linux) | Yes |
| 2.1.x (Linux) | No. Upgrade to 3.0.x |
| 2.0.x (Linux) | No. Upgrade to 3.0.x |
| 1.x (Linux) | No. Upgrade to 3.0.x |
| Earlier Windows edition (2.x, SOCKS5 proxy) | No. Replaced by 3.0 |

## Reporting a Vulnerability

Please send every bug report and security concern through the InterMux reporting portal:

**[InterMux reporting portal](https://reportary.onrender.com/p/nWQbq2dDTlsy89u6XBWG2UV0pz9-vQuR_WnRuU7U7bWUMVi5rqRlwDxhs8j_w6r9/)**

How to report:

1. Create a bug report zip. In the 3.0 window, use **Settings → Diagnostics → Save report** (**Share report** on Android). In the Tk window, click **Report issue**, then **Save bug report**. From the Linux command line, run `intermux report`. On Linux the zip is saved to `~/intermux-reports` by default; use `--out DIR` to choose another folder.
2. Open the portal and upload the zip. In the GUI, **Open reporting portal** opens the page. From the command line, `intermux report --web` opens it.
3. Describe what you did, what you expected, what happened, your distribution, and the InterMux version.

Before you upload, look through the zip. It holds logs and system details. InterMux takes out what it recognises as personal and puts a placeholder there, such as `IPv4-1` or `NETWORK-2`: your home folder and user name, the computer's or phone's name, IP and MAC addresses, Wi-Fi and carrier names, e-mail addresses, Windows account identifiers (SIDs), logins and queries in URLs, tokens and passwords. The same value has the same placeholder in the whole zip. What stays in are the apps you route, the names of network adapters, the websites and other text in log lines, so check it for anything private.

This cleaning is the same on Linux, Windows and Android.

The cleaning knows the usual ways to write these details, not every one. It can miss, for example, a password in the middle of a sentence, or an address that is part of a server's name. So look through every report before you share it.

This is a small project maintained on a best-effort basis.

## Security Model

This part is about Linux. See [Windows](#windows) and [Android](#android) below for the other two.

InterMux is split into two parts:

- **Unprivileged side.** The GUI and CLI run as your user. They never run root commands themselves.
- **Privileged helper.** Network changes (namespaces, veth pairs, routes, NAT, IP forwarding) are made by a helper started with `pkexec`. Authorization is checked by polkit under the action `org.intermux.run`, and the policy is attached to the installed binary at `/usr/lib/intermux/intermux`.

Protections in the helper:

- **Polkit scope.** The action `org.intermux.run` authorises running the installed binary through `pkexec`, and by default every use requires administrator authentication (`auth_admin`, no cached authorization). With passwordless mode on, members of the `intermux` group are not asked (see [Passwordless mode](#passwordless-mode-opt-in)). As root, the binary refuses every command except `helper`, `watch` and `passwordless` (`intermux/__main__.py`). It refuses `watch` when it was started through `pkexec`, and refuses `passwordless` through `pkexec` unless it came through the separate action `org.intermux.passwordless` (below), so through `org.intermux.run` only the helper can run.
- **Password switch.** **Settings → Authorization** (and the **No password prompts** checkbox in the Tk fallback window's header) runs `/usr/lib/intermux/intermux-passwordless on|off` through `pkexec`. polkit maps that root-owned script to the action `org.intermux.passwordless`, which always requires administrator authentication (`auth_admin`, no caching) and is never covered by the `intermux` group rule. The script accepts only `on` or `off`, and sets `INTERMUX_PASSWORDLESS_ACTION=1` before running the binary; `pkexec` clears the caller's environment, so that variable cannot reach the binary through `org.intermux.run`. Through this path the binary changes the setting only for the user in `PKEXEC_UID`, and refuses `--user` for anyone else and `--all`.
- **Watcher service.** `intermux-watch.service` runs `intermux watch` as root under systemd. It only removes bindings whose namespace has no processes left (the same work as `teardown-idle`) and re-adds dropped policy routes. It takes no input from users and never signals processes.
- **Root only.** The helper refuses to run unless its effective UID is 0. It finds the calling user from `PKEXEC_UID` or `SUDO_UID`.
- **Strict input validation.** Each request must be JSON of at most 1 MiB with only the keys `v`, `action` and `params`, a matching protocol version, and one of the known actions. Unknown parameters are rejected. Interface names must match `^[A-Za-z0-9_.:@-]{1,15}$`. Application paths must be absolute, not end in `/`, not contain `=`, be valid UTF-8 of at most 4096 bytes, and contain no NUL, CR or LF. The running-app policy must be one of `ask`, `close`, `separate`, and flags must be booleans. DNS servers must be one to four public IPv4 addresses (loopback, link-local, multicast, unspecified and reserved addresses are refused). Speed limits must be numbers from 0.064 to 100000 Mbit/s. A batch holds at most 50 operations, and only `bind`, `adopt` and `set_limit` are allowed in it. Adoption ids are 8 to 32 lowercase hexadecimal characters.
- **Whose processes are touched.** The helper takes the acting user from `PKEXEC_UID` or `SUDO_UID`, never from the request, and refuses requests from root. Stopping, restarting, moving or removing an app, removing a namespace, and routing a running app only act on processes owned by that user. Before a running process is moved into its routing group, the helper checks again that it still belongs to that user and is the same process (its start time), because a process id can be reused.
- **State file checks.** Values read back from `/var/lib/intermux/state.json` end up in cgroup, sysctl and nftables paths. Interface and namespace names, adoption slots and the adoption group path (which must be exactly `intermux/adopt-<id>`) are checked when the file is read, and entries that do not match are ignored.
- **firewalld.** When firewalld is running, the helper puts the host end of each namespace link in firewalld's `trusted` zone for the runtime only, and takes it out again before the link is deleted. The link name is checked against `^veth0_[0-9a-f]{8}$` first.
- **Namespace name lookups.** Each namespace gets its own `resolv.conf` and, on hosts that send lookups to systemd-resolved, an `nsswitch.conf` copied from the host's with the `resolve` module removed. Without that, lookups would go to the host's resolver over a Unix socket and ignore the namespace's DNS.
- **VPN connections.** The VPN connections window runs `nmcli` as your user. It does not use the root helper, so NetworkManager's own authorization applies.
- **Environment allowlist.** Only a short list of display, audio, D-Bus and locale variables is passed from your session. Values are checked for length and control characters. Paths such as `XAUTHORITY` and `WAYLAND_DISPLAY` must stay under your home or runtime directory.
- **No shell.** Every external command is an argument list. `shell=True` and `os.system` are not used.
- **Applications run as you.** The helper enters the namespace and then starts the application with `runuser -u <you>` and a clean environment (`env -i`). Applications do not run as root.
- **State lock.** Changes to `/var/lib/intermux/state.json` are serialized with a file lock. A corrupt state file is moved aside, not overwritten.

### Passwordless mode (opt-in)

By default, every network change asks for your password. Passwordless mode is off until you turn it on with `sudo intermux passwordless on`, or answer yes to the question the installer asks. The installer's question defaults to no.

- **What it allows.** Members of the `intermux` group run the helper without a password, and only from a local, active session. Any program running as you can then send the helper any request it accepts, such as binding or stopping apps, changing DNS or speed limits, or routing a running app. Requests still go through the same checks as before.
- **What it does not allow.** It does not give a root shell. The helper accepts only its own requests, and the binary refuses every other command as root. It cannot change its own setting: `passwordless on` and `off` need real sudo, or the administrator password through the window's switch, and refuse to run through the helper's `pkexec` action. Other users' routed apps and interfaces stay protected, as described under "Whose processes are touched" above.
- **Sessions.** The polkit rule applies only to local, active sessions. SSH and other inactive sessions still get the password prompt.
- **Files it installs.** The rule is one of these files, depending on the polkit version. Both are owned by root and readable by everyone.
  - `/etc/polkit-1/rules.d/49-intermux-passwordless.rules` on polkit 0.106 and newer (a JavaScript rule).
  - `/etc/polkit-1/localauthority/50-local.d/49-intermux-passwordless.pkla` on polkit 0.105, such as Ubuntu 22.04.

  InterMux also writes a marker file, `/var/lib/intermux/passwordless.json`, and uses the `intermux` group.
- **Turning it off.** Run `sudo intermux passwordless off` for your user, or `sudo intermux passwordless off --all` to remove the rule for everyone. The `--all` form also deletes the `intermux` group if InterMux created it. Uninstalling InterMux turns the mode off too.
- **The helper is the boundary.** With passwordless mode on, no password stands between a program running as you and the helper. Any bug in the helper's input checks or access checks matters more than it does by default, so please report such bugs as described above.

### What InterMux Does Not Protect Against

- **Network namespaces isolate routing, not the application.** A bound app runs as you and can read your files, just like any other program you start. Do not bind software you do not trust.
- **Anyone authorized by polkit can change bindings.** Changes to network setup are allowed for users that polkit authorizes. This is normally administrators, and members of the `intermux` group when passwordless mode is on.
- **DNS and speed limits are shared.** Apps bound to the same interface share one namespace, so its DNS servers and speed limit apply to all of them. A user cannot change them while another user has apps on that interface. Removing the namespace stops only the requesting user's processes and is refused while another user still has processes in it.
- **A shifted app is not fully contained.** "Shift current session" routes the connections an app opens after the move through the chosen interface. Connections it already had open are ended. When **Reconnect open connections when moving an app** is off, they keep their old route until they reconnect. Its name lookups (port 53) deliberately keep the system's normal route, so the DNS servers see those queries. Other IPv6 is rejected so that it cannot leave by another route.
- **VPN files are trusted.** Importing a WireGuard or OpenVPN file hands it to NetworkManager. A VPN configuration can contain routes and scripts, so import only files you trust.
- **The application binary is trusted.** The helper checks that the path is absolute and well formed (no trailing slash, no `=`, no control characters, valid UTF-8, at most 4096 bytes). Whether the file exists and is executable is checked before a request is sent, by the unprivileged CLI and GUI (`resolve_app_path`). The helper does not check the file's existence itself, and the launch fails if the file is missing. InterMux does not verify the program's contents.

### Windows

- **Two parts.** The window and the tray run as you, without administrator rights. The InterMux Engine service runs as SYSTEM. Setup asks for administrator rights once, to install the files in `C:\Program Files\InterMux` and to create the service.
- **The engine pipe.** The window and the tray talk to the service over `\\.\pipe\ProtectedPrefix\Administrators\InterMux\engine`. Windows lets only administrators and the system create a pipe with a name of this kind. The window also checks that the pipe belongs to them before it sends anything, and does not talk to it otherwise. Every signed-in user of the computer can connect to the engine, without a password prompt. Other computers cannot. Windows tells the engine which user is calling; the engine does not trust the request for that. Requests are JSON of at most 256 KiB, with known actions only. The [table in windows/README.md](windows/README.md#several-users-on-one-computer) lists each action, what it touches and who may use it.
- **Whose apps are touched.** A user can only route, move or remove the route of their own apps, and the engine stops only processes that belong to the caller.
- **What users share.** Only the "Reconnect open connections" setting, which holds for the whole computer. A user can change it only while no other user has a route; otherwise it takes an administrator. Routes, DNS servers and speed limits belong to the user who set them and apply to that user's routes only, also when two users route apps to the same network adapter. **Reset everything** removes the user's own, and those of everyone when InterMux runs with administrator rights. A user sees only their own routed apps.
- **Limits of this.** The engine works on at most 16 requests of one user at a time and holds at most 64 connections; one that sends nothing makes room for a new one. A user can have up to 256 apps opened on a network, 20 running apps moved to one, 64 saved routes, and speed limits for up to 64 networks that are not connected. All users still share the engine and the network adapters, so one user's heavy traffic can slow down the others.
- **Files.** The engine refuses to start when a normal user could change its program or its folder. `C:\ProgramData\InterMux`, with the engine's state and logs, belongs to the administrators, and only they and the system can open it. Setup and the engine check that each time. A folder of that name is not used when it belongs to somebody else, when anyone but administrators and the system may change it or a file in it, or when it is a link to another place. It is moved aside as `InterMux.replaced-` and a number, and a new one is made. The window then says where the old folder is. The same happens after someone clicks "Continue" in Explorer to open `C:\ProgramData\InterMux`: Windows gives that account full control of the folder. To read a log, use a report, or an editor started as administrator. The engine does not follow links inside the folder either. For a report, the engine sends the window the end of `engine.log` and `setup.log` after it has taken out the SIDs, names, folders and apps of other users; it never reads another file for a request. When setup fails, it leaves the error in `setup-result.txt` there, which only administrators and the user who started that setup can read.
- **Service rights.** Every signed-in user can start the service. Only administrators can stop it or change it, and no request over the pipe ends it.
- **Any program running as you** can send the engine the same requests as the window, as with passwordless mode on Linux.

### Android

- **No root and no account.** The app is a VPN on the phone itself. Only the routed apps enter it. It does not decrypt their traffic. For optional update checks and the newsletter, see [Network Requests](#network-requests).
- **What other apps can reach.** Another app can open the InterMux window, as the home screen does, open the setup screen of an App switch widget, which changes nothing without your tap, and read the widget icons. The shortcuts, the screen that moves an app, the widgets and the start at boot are closed to other apps, and the VPN service and the Quick Settings tile are open to Android only. Turning the VPN off and moving an app to another network are up to you. When another app opens InterMux, saved routes may come back, as when you open it yourself. Screens of InterMux never share a task with another app.
- **Screens on top.** On Android 10 and 11, an app that you allowed to display over other apps can cover InterMux's window.
- **Widget icons.** They are read-only and have random file names, so other apps cannot use them to find out which apps you route.
- **Reports and logs** stay in the app's private storage until you share them, and **Share report** and **Share log** clean them first (see [above](#reporting-a-vulnerability)). The app's data is excluded from Android's backup.
- **Debug builds** have an extra screen and a test receiver that release builds do not have. Only `adb` can use the receiver.

### Known limitations

These are about Linux.

- **Reset removes some rules it did not create.** Reset removes NAT and firewall rules in InterMux's `10.200.x.x` range even when another program made them.
- **IPv4 forwarding is turned on for the whole system.** While InterMux routes apps, it turns on IPv4 forwarding for the whole system.
- **A temporary folder name can be blocked.** Another local user can block your temporary folder name under `/tmp`. The bind then fails with an unsafe-path error.
- **Bound apps are visible to other users.** Every local user can read the list of bound apps in `/var/lib/intermux/state.json`.

### Network Requests

- **Check public IP contacts a public IP service.** The **Check public IP** button (`intermux verify`) sends a request to `https://api.ipify.org` from inside the selected interface's network namespace, so that service sees the public IP address of that connection. The Windows and Android apps do the same. Nothing else in InterMux contacts this address.
- **The update check reads one file.** When InterMux opens, at most once a day, it reads `https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/update.json` over the default network. The request has no version, system name or identifier: its `User-Agent` is `InterMux` for everyone. As with any request, GitHub sees your IP address. The check runs as your user, never as root or in the Windows service. InterMux treats the answer as untrusted: it limits size and time, follows no redirects, rejects a file that breaks any rule, and opens links only to this project's releases or intermux.me. It only shows a notice and never downloads or installs anything. Turn the check off in Settings → Updates.
- **DNS servers are probed.** When InterMux sets up or changes the DNS of an interface, it sends one test query for the root name servers to each configured server from inside the namespace, to put the servers that answer first. The Windows and Android apps do this when you set the servers. If a network's own servers do not answer, they try `1.1.1.1` and `9.9.9.9` through the same network.
- **The newsletter contacts the InterMux mailing-list server.** This is `https://bydel.rishi.website`, over HTTPS. The window (Linux and Windows) and the Android app contact it themselves, never as root; the window uses the default network. InterMux does not report which apps, networks or routes you use.
  - **When it asks.** It is optional, offered from the third opening once a route has worked. **Maybe later** brings it back once, 3 days later at the earliest. It is never offered more than twice, and never after **Don't ask again** or a sign-up. You can sign up any time in Settings.
  - **Before you sign up,** InterMux reads the list's public settings when it is about to offer the newsletter, to see whether sign-up is open. The request carries nothing about you or this device. InterMux offers the newsletter at most twice; after that, or after **Don't ask again** or a sign-up, it no longer asks the server.
  - **When you press Subscribe,** it sends your email address, your name if you gave one, the platform, the InterMux version, whether that is a beta or a stable build (a beta version signs up for beta and stable news; a stable version and the website sign up for stable news only), and a random number made only for this. Without a connection it tries again later, keeping your address and name on your device only until the sign-up is sent or cancelled.
  - **Against abuse,** the server counts requests per IP address. It keeps only a scrambled form of the address for that, for a short time, and never with your sign-up. Sometimes it asks you to finish in your browser, where Cloudflare checks that you are a person.
  - **While a sign-up exists,** InterMux checks about once a day whether it is still active, and reads the list's settings again. The check sends the random number, platform, version and build type. While the sign-up is unfinished, InterMux also checks when you come back to it and while Settings is open, at most every 30 seconds. Once a check says that you have unsubscribed, the checks stop.
  - **The server keeps,** with your email address: the name, where and when you signed up and confirmed, what you chose to receive, which emails were sent to you, and whether they arrived, the random number, and the platform, version, build type and date of the last check. An address that is not confirmed is deleted after 7 days.
  - **Leaving.** Every newsletter email has an unsubscribe link. If you signed up in the app, you can also unsubscribe in its Settings.
  - **On your device** InterMux keeps the random number, the state of the sign-up and your answer to the offer. The window keeps them in its settings folder (`~/.config/intermux`, or `%LOCALAPPDATA%\InterMux` on Windows), on Linux readable only by you. Android keeps them in the app's private storage, which is left out of backups. Your address and name are stored there only while a sign-up is being sent or waits for a connection.
- **Bug reports are saved locally and upload nothing.** "Save report" ("Save bug report" in the Tk window, or `intermux report`) only writes a zip to your own disk (default `~/intermux-reports` on Linux, `%LOCALAPPDATA%\InterMux\reports` on Windows). You decide whether to share one. "Open reporting portal" only opens the portal page in your browser, where you upload the zip yourself. No credentials are bundled with InterMux.

If you find a case where any of these protections can be bypassed, please report it as described above.
